import { useMemo, useState, type FormEvent, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon, type IconSvgElement } from '@hugeicons/react'
import { FlashIcon, Folder01Icon, Notification03Icon, UnavailableIcon, UserMultiple02Icon } from '@hugeicons/core-free-icons'
import type { ContactAggregation, ContactSenderPreview, MailCategory } from '@/generated/accounts'
import { Avatar, AvatarFallback } from '@/components/ui/avatar'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { toast } from '@/components/ui/toast'
import { ContactAggregationDialog, GroupingModeSelect, RenameAggregationDialog } from '@/features/mail/contact-aggregation-dialog'
import { categoryDisplayName } from '@/features/mail/category-utils'
import { avatarHue, formatListTime, initials } from '@/features/mail/format'
import { useContactDirectory } from '@/features/contacts/contact-directory'
import { defaultRuleName, effectiveRuleName, ruleKey } from '@/features/mail/use-contact-aggregation'
import { useMailCategories } from '@/features/mail/use-mail-categories'
import { isExactSenderAddress, normalizeSenderAddress, useSenderRules } from '@/features/mail/use-sender-rules'
import type { MailxClient } from '@/lib/mailx-client'
import { contactKeys, mailKeys, ruleKeys } from '@/lib/query-client'
import { IncomingRulesTab } from './incoming-rules-tab'
import type { MailRulePrefill } from './mail-rule-utils'
import { SettingsGroup, SettingsLoadError, SettingsPage, SettingsRow, SettingsSaveError } from './settings-layout'
import { useSettings, useUpdateMailSettings, useUpdateNotifications } from './settings-queries'

export type ContactsTab = 'incoming' | 'priority' | 'categories' | 'grouped' | 'muted' | 'blocked'

/** Mail automation rules and sender preferences: incoming rules, priority senders, category rules, grouped senders, muted notifications, and blocked senders. */
export function ContactsPane({ client, initialTabRequest, onViewContact, onManageCategories }: {
  client: MailxClient
  initialTabRequest?: { tab: ContactsTab; nonce: number; ruleDraft?: MailRulePrefill }
  onViewContact?: (person: { address: string; senderName?: string | null; name: string | null }) => void
  onManageCategories?: () => void
}) {
  useTranslation()
  const queryClient = useQueryClient()
  const [tab, setTab] = useState<ContactsTab>(initialTabRequest?.tab ?? 'incoming')
  const [appliedRequestNonce, setAppliedRequestNonce] = useState<number | undefined>(initialTabRequest?.nonce)
  const [pendingRuleDraft, setPendingRuleDraft] = useState<{ draft: MailRulePrefill; nonce: number } | null>(() => (
    initialTabRequest?.ruleDraft
      ? { draft: initialTabRequest.ruleDraft, nonce: initialTabRequest.nonce }
      : null
  ))
  const [newCategory, setNewCategory] = useState<MailCategory>('notifications')
  const [groupedAddMode, setGroupedAddMode] = useState<'exempt' | 'group'>('exempt')
  const [draft, setDraft] = useState('')
  const [inputError, setInputError] = useState<string | null>(null)
  const [suggestionsOpen, setSuggestionsOpen] = useState(false)
  const [renameRule, setRenameRule] = useState<ContactAggregation | null>(null)
  const [addScopePrompt, setAddScopePrompt] = useState<{ address: string; preview: ContactSenderPreview } | null>(null)
  const [inspectingAddress, setInspectingAddress] = useState(false)
  if (initialTabRequest && initialTabRequest.nonce !== appliedRequestNonce) {
    setAppliedRequestNonce(initialTabRequest.nonce)
    setTab(initialTabRequest.tab)
    if (initialTabRequest.ruleDraft) {
      setPendingRuleDraft({ draft: initialTabRequest.ruleDraft, nonce: initialTabRequest.nonce })
    }
    setInputError(null)
    setSuggestionsOpen(false)
  }

  const mailRules = useQuery({
    queryKey: ruleKeys.list(),
    queryFn: () => client.listMailRules(),
  })
  const senderRules = useSenderRules(client)
  const { categories, enabledCategories, categoriesById } = useMailCategories(client)
  const aggregations = useQuery({
    queryKey: contactKeys.aggregations(),
    queryFn: () => client.listContactAggregations(),
  })
  const groupMutation = useMutation({
    mutationFn: ({ address, aggregated, senderName, customName, groupBySubject, exempt }: {
      address: string
      aggregated: boolean
      senderName?: string | null
      customName?: string | null
      groupBySubject?: boolean
      exempt?: boolean
    }) => {
      const hasOptions = Boolean(senderName || customName || exempt) || groupBySubject !== undefined
      return hasOptions
        ? client.setContactAggregation(address, aggregated, {
            ...(senderName ? { senderName } : {}),
            ...(customName ? { customName } : {}),
            ...(groupBySubject !== undefined ? { groupBySubject } : {}),
            ...(exempt ? { exempt: true } : {}),
          })
        : client.setContactAggregation(address, aggregated)
    },
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: contactKeys.aggregations() })
      void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    },
    onError: (error, variables) => {
      toast.error(
        variables.aggregated || variables.exempt === false ? t('settings:contactsGroupFailed') : t('settings:contactsUngroupFailed'),
        { description: errorText(error) },
      )
    },
  })
  const settings = useSettings(client)
  const updateMail = useUpdateMailSettings(client)
  const updateNotifications = useUpdateNotifications(client)
  const contactDirectory = useContactDirectory()

  const trimmedDraft = draft.trim()
  const suggestions = useQuery({
    queryKey: [...contactKeys.all, 'suggest', trimmedDraft],
    queryFn: () => client.suggestContacts(trimmedDraft, 6),
    enabled: suggestionsOpen && trimmedDraft.length > 0,
  })

  const metaByAddress = useMemo(() => {
    const map = new Map<string, { name: string | null; messageCount: number; latestReceivedAt: string | null }>()
    for (const rule of aggregations.data ?? []) {
      if (rule.senderName) continue
      const saved = contactDirectory.nameFor(rule.address)
      map.set(normalizeSenderAddress(rule.address), {
        name: saved ?? (rule.name?.trim() || null),
        messageCount: rule.messageCount,
        latestReceivedAt: rule.latestReceivedAt,
      })
    }
    for (const rule of senderRules.rules) {
      const key = normalizeSenderAddress(rule.address)
      const saved = contactDirectory.nameFor(rule.address)
      const prev = map.get(key)
      if (!prev) {
        map.set(key, {
          name: saved ?? (rule.name?.trim() || null),
          messageCount: rule.messageCount,
          latestReceivedAt: rule.latestReceivedAt,
        })
      } else if (saved) {
        prev.name = saved
      } else if (!prev.name && rule.name?.trim()) {
        prev.name = rule.name.trim()
      }
    }
    return map
  }, [aggregations.data, contactDirectory, senderRules.rules])

  if (senderRules.isLoading && aggregations.isPending) {
    return <Delayed><div className="flex justify-center p-10"><Spinner className="size-5" /></div></Delayed>
  }

  const allAggregationRules = aggregations.data ?? []
  const ruleList = allAggregationRules.filter((rule) => !rule.exempt)
  const exemptList = allAggregationRules.filter((rule) => rule.exempt)
  const autoGroupSenders = settings.data?.settings.mail.autoGroupSenders ?? false
  const priorityList = senderRules.priorityRules
  const categorizedList = senderRules.categorizedRules
  const blockedList = senderRules.blockedRules
  const categoryLabels: Record<string, string> = Object.fromEntries(
    categories.map((cat) => [cat.id, categoryDisplayName(cat)]),
  )
  const selectableCategoryIds = enabledCategories.map((cat) => cat.id)
  const effectiveNewCategory: MailCategory = selectableCategoryIds.includes(newCategory)
    ? newCategory
    : (selectableCategoryIds[0] ?? 'personal')
  const mutedReady = !settings.isPending && !settings.isError && Boolean(settings.data)
  const mutedSenders = settings.data?.settings.notifications.mutedSenders ?? []

  const unmute = (address: string) => {
    const target = normalizeSenderAddress(address)
    const next = mutedSenders.filter((item) => normalizeSenderAddress(item) !== target)
    updateNotifications.mutate({ mutedSenders: next })
  }

  const addAddress = async (raw: string) => {
    const normalized = normalizeSenderAddress(raw)
    if (!isExactSenderAddress(normalized)) {
      setInputError(t('settings:contactsInvalidAddress'))
      return
    }
    if (tab === 'blocked' && senderRules.isOwnAddress(normalized)) {
      setInputError(t('settings:contactsCannotBlockOwnAddress'))
      return
    }
    if (tab === 'muted' && !mutedReady) return
    setInputError(null)
    setSuggestionsOpen(false)

    let ok: boolean
    if (tab === 'priority') {
      ok = await senderRules.setPriority(normalized, true)
    } else if (tab === 'categories') {
      ok = await senderRules.setCategoryOverride(normalized, effectiveNewCategory)
    } else if (tab === 'blocked') {
      ok = await senderRules.blockSender(normalized, { silentToast: true })
    } else if (tab === 'grouped') {
      if (autoGroupSenders && groupedAddMode === 'exempt') {
        try {
          await groupMutation.mutateAsync({ address: normalized, aggregated: false, exempt: true })
          ok = true
        } catch {
          ok = false
        }
      } else {
        let preview: ContactSenderPreview
        setInspectingAddress(true)
        try {
          preview = await client.inspectContactAggregation(normalized)
        } catch (error) {
          toast.error(t('settings:contactsGroupFailed'), { description: errorText(error) })
          return
        } finally {
          setInspectingAddress(false)
        }
        if (preview.distinctSenderCount >= 2 || preview.existingSubRuleCount > 0) {
          setAddScopePrompt({ address: preview.address, preview })
          return
        }
        try {
          await groupMutation.mutateAsync({ address: normalized, aggregated: true })
          ok = true
        } catch {
          ok = false
        }
      }
    } else {
      const exists = mutedSenders.some((item) => normalizeSenderAddress(item) === normalized)
      if (exists) {
        ok = true
      } else {
        try {
          await updateNotifications.mutateAsync({ mutedSenders: [...mutedSenders, normalized] })
          ok = true
        } catch {
          ok = false
        }
      }
    }
    if (ok) {
      setDraft('')
    }
  }

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault()
    void addAddress(draft)
  }

  const switchTab = (next: ContactsTab) => {
    setTab(next)
    setInputError(null)
    setSuggestionsOpen(false)
  }

  const tabLabel = (label: string, count: number) =>
    count > 0 ? t('settings:contactsTabCount', { label, count }) : label

  const busyAdding = senderRules.isPending || groupMutation.isPending || updateNotifications.isPending || inspectingAddress
  const suggestionItems = suggestions.data ?? []

  const incomingRuleCount = mailRules.data?.length ?? 0
  const groupMeta: Record<Exclude<ContactsTab, 'incoming'>, { title: string; description: string; emptyIcon: IconSvgElement; emptyTitle: string; emptyDescription: string }> = {
    priority: {
      title: t('settings:contactsPriorityTitle'),
      description: t('settings:contactsPriorityDescription'),
      emptyIcon: FlashIcon,
      emptyTitle: t('settings:contactsPriorityEmptyTitle'),
      emptyDescription: t('settings:contactsPriorityDescription'),
    },
    categories: {
      title: t('settings:contactsCategoriesTitle'),
      description: t('settings:contactsCategoriesDescription'),
      emptyIcon: Folder01Icon,
      emptyTitle: t('settings:contactsCategoriesEmptyTitle'),
      emptyDescription: t('settings:contactsCategoriesDescription'),
    },
    grouped: {
      title: t('settings:contactsGroupedTitle'),
      description: t('settings:contactsGroupedDescription'),
      emptyIcon: UserMultiple02Icon,
      emptyTitle: t('settings:contactsEmptyTitle'),
      emptyDescription: t('settings:contactsGroupedDescription'),
    },
    muted: {
      title: t('settings:contactsMutedTitle'),
      description: t('settings:contactsMutedDescription'),
      emptyIcon: Notification03Icon,
      emptyTitle: t('settings:contactsMutedEmptyTitle'),
      emptyDescription: t('settings:contactsMutedDescription'),
    },
    blocked: {
      title: t('settings:contactsBlockedTitle'),
      description: t('settings:contactsBlockedDescription'),
      emptyIcon: UnavailableIcon,
      emptyTitle: t('settings:contactsBlockedEmptyTitle'),
      emptyDescription: t('settings:contactsBlockedDescription'),
    },
  }

  return (
    <SettingsPage>
      <Tabs value={tab} onValueChange={(value) => switchTab(value as ContactsTab)} className="gap-4">
        <TabsList className="max-w-full justify-start overflow-x-auto group-data-horizontal/tabs:h-auto group-data-horizontal/tabs:min-h-8">
          <TabsTrigger value="incoming" className="shrink-0">{tabLabel(t('settings:contactsTabIncoming'), incomingRuleCount)}</TabsTrigger>
          <TabsTrigger value="priority" className="shrink-0">{tabLabel(t('settings:contactsTabPriority'), priorityList.length)}</TabsTrigger>
          <TabsTrigger value="categories" className="shrink-0">{tabLabel(t('settings:contactsTabCategories'), categorizedList.length)}</TabsTrigger>
          <TabsTrigger value="grouped" className="shrink-0">{tabLabel(t('settings:contactsTabGrouped'), ruleList.length + (autoGroupSenders ? exemptList.length : 0))}</TabsTrigger>
          <TabsTrigger value="muted" className="shrink-0">{tabLabel(t('settings:contactsTabMuted'), mutedSenders.length)}</TabsTrigger>
          <TabsTrigger value="blocked" className="shrink-0">{tabLabel(t('settings:contactsTabBlocked'), blockedList.length)}</TabsTrigger>
        </TabsList>

        {tab !== 'incoming' && (
        <form onSubmit={handleSubmit} className="relative flex flex-col gap-1.5">
          <div className="flex items-center gap-2">
            <Input
              value={draft}
              onChange={(event) => {
                setDraft(event.target.value)
                if (inputError) setInputError(null)
                setSuggestionsOpen(true)
              }}
              onFocus={() => setSuggestionsOpen(true)}
              onBlur={() => setSuggestionsOpen(false)}
              onKeyDown={(event) => {
                if (event.key === 'Escape' && suggestionsOpen && suggestionItems.length > 0) {
                  event.stopPropagation()
                  setSuggestionsOpen(false)
                }
              }}
              placeholder={t('settings:contactsAddPlaceholder')}
              aria-label={t('settings:contactsAddPlaceholder')}
              aria-invalid={inputError ? true : undefined}
              disabled={busyAdding}
              className="flex-1"
            />
            {tab === 'categories' && (
              <Select
                value={effectiveNewCategory}
                items={categoryLabels}
                disabled={busyAdding}
                onValueChange={(value: MailCategory | null) => { if (value) setNewCategory(value) }}
              >
                <SelectTrigger aria-label={t('settings:contactsCategorySelect')} className="w-32">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {enabledCategories.map((cat) => (
                    <SelectItem key={cat.id} value={cat.id}>{categoryDisplayName(cat)}</SelectItem>
                  ))}
                </SelectContent>
              </Select>
            )}
            {tab === 'grouped' && autoGroupSenders && (
              <Select
                value={groupedAddMode}
                items={{
                  exempt: t('settings:contactsAddModeExempt'),
                  group: t('settings:contactsAddModeGroup'),
                }}
                disabled={busyAdding}
                onValueChange={(value: 'exempt' | 'group' | null) => { if (value) setGroupedAddMode(value) }}
              >
                <SelectTrigger aria-label={t('settings:contactsGroupedTitle')} className="w-32">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="exempt">{t('settings:contactsAddModeExempt')}</SelectItem>
                  <SelectItem value="group">{t('settings:contactsAddModeGroup')}</SelectItem>
                </SelectContent>
              </Select>
            )}
            <Button type="submit" size="sm" disabled={busyAdding || !trimmedDraft || (tab === 'muted' && !mutedReady)}>
              {t('settings:contactsAddButton')}
            </Button>
          </div>
          {inputError && <p role="alert" className="text-xs text-destructive">{inputError}</p>}
          {suggestionsOpen && trimmedDraft.length > 0 && suggestionItems.length > 0 && (
            <ul
              role="listbox"
              aria-label={t('settings:contactsSuggestionsLabel')}
              className="absolute top-10 right-0 left-0 z-20 flex max-h-52 flex-col overflow-y-auto rounded-lg bg-popover p-1 text-popover-foreground shadow-md ring-1 ring-border/70"
            >
              {suggestionItems.map((item) => (
                <li key={item.address}>
                  <button
                    type="button"
                    onMouseDown={(event) => {
                      event.preventDefault()
                      void addAddress(item.address)
                    }}
                    className="flex w-full cursor-pointer items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-xs transition-colors hover:bg-accent hover:text-accent-foreground"
                  >
                    <span className="truncate font-medium text-foreground">{item.name?.trim() || item.address}</span>
                    {item.name?.trim() && <span className="truncate text-muted-foreground">{item.address}</span>}
                  </button>
                </li>
              ))}
            </ul>
          )}
        </form>
        )}

        <TabsContent value="incoming" data-settings-anchor="contacts.incoming">
          <IncomingRulesTab
            client={client}
            pendingDraft={pendingRuleDraft}
            onDraftConsumed={() => setPendingRuleDraft(null)}
          />
        </TabsContent>

        <TabsContent value="priority" data-settings-anchor="contacts.priority">
          <SettingsGroup
            title={groupMeta.priority.title}
            description={priorityList.length > 0 ? groupMeta.priority.description : undefined}
          >
            {senderRules.isLoading ? (
              <Delayed><div className="flex justify-center p-6"><Spinner className="size-5" /></div></Delayed>
            ) : senderRules.isError ? (
              <SettingsLoadError
                message={t('settings:contactsLoadFailed')}
                error={senderRules.error}
                onRetry={() => void senderRules.refetch()}
                disabled={senderRules.isPending}
              />
            ) : priorityList.length === 0 ? (
              <ContactsEmpty {...groupMeta.priority} />
            ) : (
              <ul className="-mx-2 flex flex-col">
                {priorityList.map((rule) => {
                  const name = contactDirectory.nameFor(rule.address) ?? (rule.name?.trim() || null)
                  return (
                    <ContactRuleRow
                      key={rule.address}
                      address={rule.address}
                      name={name}
                      subtitle={countSubtitle(rule.messageCount, rule.latestReceivedAt)}
                      onViewContact={onViewContact ? () => onViewContact({ address: rule.address, name }) : undefined}
                      actionLabel={t('settings:contactsRemovePriority')}
                      actionAriaLabel={t('settings:contactsRemovePriorityLabel', { name: name ?? rule.address })}
                      busy={senderRules.isPending}
                      onAction={() => void senderRules.setPriority(rule.address, false)}
                    />
                  )
                })}
              </ul>
            )}
          </SettingsGroup>
        </TabsContent>

        <TabsContent value="categories" data-settings-anchor="contacts.categories">
          <SettingsGroup
            title={groupMeta.categories.title}
            description={categorizedList.length > 0 ? groupMeta.categories.description : undefined}
          >
            {onManageCategories && (
              <div className="mb-2 flex justify-end">
                <Button type="button" variant="link" size="sm" className="h-auto px-0 text-xs" onClick={onManageCategories}>
                  {t('settings:openCategoriesLink')}
                </Button>
              </div>
            )}
            {senderRules.isLoading ? (
              <Delayed><div className="flex justify-center p-6"><Spinner className="size-5" /></div></Delayed>
            ) : senderRules.isError ? (
              <SettingsLoadError
                message={t('settings:contactsLoadFailed')}
                error={senderRules.error}
                onRetry={() => void senderRules.refetch()}
                disabled={senderRules.isPending}
              />
            ) : categorizedList.length === 0 ? (
              <ContactsEmpty {...groupMeta.categories} />
            ) : (
              <ul className="-mx-2 flex flex-col">
                {categorizedList.map((rule) => {
                  const name = contactDirectory.nameFor(rule.address) ?? (rule.name?.trim() || null)
                  const label = name ?? rule.address
                  const effective: MailCategory = rule.categoryOverride ?? rule.detectedCategory ?? 'personal'
                  const showMainSwitch = effective !== 'personal'
                  return (
                    <li key={rule.address} className="flex flex-wrap items-center gap-3 rounded-lg px-2 py-2">
                      <Avatar>
                        <AvatarFallback className="text-white" style={{ backgroundColor: `hsl(${avatarHue(rule.address)} 45% 42%)` }}>
                          {initials({ name, address: rule.address })}
                        </AvatarFallback>
                      </Avatar>
                      <div className="flex min-w-0 flex-1 flex-col">
                        <span className="truncate text-sm font-medium select-text" title={label}>{label}</span>
                        {name && <span className="truncate text-xs text-muted-foreground select-text" title={rule.address}>{rule.address}</span>}
                        <span className="truncate text-xs text-muted-foreground">
                          {countSubtitle(rule.messageCount, rule.latestReceivedAt)}
                        </span>
                      </div>
                      <div className="flex shrink-0 items-center gap-2">
                        {showMainSwitch && (
                          <label className="flex items-center gap-1.5 text-xs text-muted-foreground">
                            <span>{t('settings:contactsShowInMainListShort')}</span>
                            <Switch
                              size="sm"
                              aria-label={t('settings:contactsShowInMainListLabel', { name: label })}
                              checked={rule.isPriority || Boolean(rule.showInMainList)}
                              disabled={senderRules.isPending || rule.isPriority}
                              onCheckedChange={(checked) => void senderRules.setShowInMainList(rule.address, checked)}
                            />
                          </label>
                        )}
                        <Select
                          value={effective}
                          items={{
                            ...categoryLabels,
                            [effective]: categoryLabels[effective] ?? categoryDisplayName(effective, categoriesById),
                          }}
                          disabled={senderRules.isPending}
                          onValueChange={(value: MailCategory | null) => {
                            if (value) void senderRules.setCategoryOverride(rule.address, value)
                          }}
                        >
                          <SelectTrigger aria-label={t('settings:contactsCategoryRowLabel', { name: label })} className="h-8 w-28 text-xs">
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            {enabledCategories.map((cat) => (
                              <SelectItem key={cat.id} value={cat.id}>{categoryDisplayName(cat)}</SelectItem>
                            ))}
                            {!selectableCategoryIds.includes(effective) && (
                              <SelectItem value={effective}>{categoryDisplayName(effective, categoriesById)}</SelectItem>
                            )}
                          </SelectContent>
                        </Select>
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          disabled={senderRules.isPending}
                          aria-label={t('settings:contactsResetCategoryLabel', { name: label })}
                          onClick={() => void senderRules.resetCategoryRule(rule.address)}
                        >
                          {t('settings:contactsResetCategory')}
                        </Button>
                      </div>
                    </li>
                  )
                })}
              </ul>
            )}
          </SettingsGroup>
        </TabsContent>

        <TabsContent value="grouped" data-settings-anchor="contacts.grouped" className="flex flex-col gap-6">
          <SettingsGroup
            title={groupMeta.grouped.title}
            description={ruleList.length > 0 ? groupMeta.grouped.description : undefined}
          >
            <SettingsRow
              label={t('settings:autoGroupSenders')}
              description={t('settings:autoGroupSendersHint')}
              htmlFor="contacts.autoGroupSenders"
            >
              <Switch
                id="contacts.autoGroupSenders"
                checked={autoGroupSenders}
                disabled={!settings.data}
                onCheckedChange={(next) => {
                  updateMail.mutate({ autoGroupSenders: next }, {
                    onSuccess: () => {
                      void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
                    },
                  })
                }}
              />
            </SettingsRow>
            <SettingsSaveError update={updateMail} fields={['autoGroupSenders']} />
            {aggregations.isError ? (
              <SettingsLoadError
                message={t('settings:contactsLoadFailed')}
                error={aggregations.error}
                onRetry={() => void aggregations.refetch()}
                disabled={aggregations.isFetching}
              />
            ) : ruleList.length === 0 ? (
              <ContactsEmpty {...groupMeta.grouped} />
            ) : (
              <ul className="-mx-2 flex flex-col">
                {ruleList.map((rule) => {
                  const label = rule.customName?.trim() || (!rule.senderName ? contactDirectory.nameFor(rule.address) : null) || effectiveRuleName(rule)
                  const nameForRow = label === rule.address ? null : label
                  const key = ruleKey(rule.address, rule.senderName)
                  const secondaryLine = rule.senderName
                    ? `${t('settings:contactsScopeSender', { name: rule.senderName })} · ${rule.address}`
                    : nameForRow
                      ? (rule.multiSenderAddress
                          ? `${t('settings:contactsScopeAllAtAddress')} · ${rule.address}`
                          : rule.address)
                      : (rule.multiSenderAddress ? t('settings:contactsScopeAllAtAddress') : null)
                  return (
                    <ContactRuleRow
                      key={key}
                      address={rule.address}
                      name={nameForRow}
                      secondaryLine={secondaryLine}
                      subtitle={countSubtitle(rule.messageCount, rule.latestReceivedAt)}
                      extraAction={<GroupingModeSelect
                        value={Boolean(rule.groupBySubject)}
                        disabled={groupMutation.isPending}
                        label={t('mail:groupModeFor', { name: label })}
                        onChange={(groupBySubject) => groupMutation.mutate({
                          address: rule.address, aggregated: true,
                          senderName: rule.senderName, customName: rule.customName, groupBySubject,
                        })}
                      />}
                      onViewContact={onViewContact
                        ? () => onViewContact({ address: rule.address, senderName: rule.senderName ?? null, name: label })
                        : undefined}
                      secondaryActionLabel={t('settings:contactsRenameGroup')}
                      secondaryActionAriaLabel={t('settings:contactsRenameGroupLabel', { name: label })}
                      onSecondaryAction={() => setRenameRule(rule)}
                      actionLabel={t('settings:contactsUngroup')}
                      actionAriaLabel={t('settings:contactsUngroupLabel', { name: label })}
                      busy={groupMutation.isPending
                        && groupMutation.variables?.address === rule.address
                        && (groupMutation.variables?.senderName ?? null) === (rule.senderName ?? null)}
                      onAction={() => {
                        const hasOtherActiveSubRules = Boolean(rule.senderName) && ruleList.some((other) =>
                          other.address === rule.address
                          && Boolean(other.senderName)
                          && ruleKey(other.address, other.senderName) !== key,
                        )
                        const exemptWholeAddress = autoGroupSenders && !hasOtherActiveSubRules
                        groupMutation.mutate({
                          address: rule.address,
                          senderName: exemptWholeAddress ? null : (rule.senderName ?? null),
                          aggregated: false,
                          ...(exemptWholeAddress ? { exempt: true } : {}),
                        })
                      }}
                    />
                  )
                })}
              </ul>
            )}
          </SettingsGroup>
          {(autoGroupSenders || exemptList.length > 0) && (
            <SettingsGroup
              title={t('settings:contactsExemptTitle')}
              description={exemptList.length > 0 ? t('settings:contactsExemptDescription') : undefined}
            >
              {exemptList.length === 0 ? (
                <ContactsEmpty
                  emptyIcon={UserMultiple02Icon}
                  emptyTitle={t('settings:contactsExemptEmptyTitle')}
                  emptyDescription={t('settings:contactsExemptDescription')}
                />
              ) : (
                <ul className="-mx-2 flex flex-col">
                  {exemptList.map((rule) => {
                    const label = (!rule.senderName ? contactDirectory.nameFor(rule.address) : null) || effectiveRuleName(rule)
                    const nameForRow = label === rule.address ? null : label
                    const key = ruleKey(rule.address, rule.senderName)
                    const secondaryLine = rule.senderName
                      ? `${t('settings:contactsScopeSender', { name: rule.senderName })} · ${rule.address}`
                      : nameForRow
                        ? rule.address
                        : null
                    return (
                      <ContactRuleRow
                        key={key}
                        address={rule.address}
                        name={nameForRow}
                        secondaryLine={secondaryLine}
                        subtitle={countSubtitle(rule.messageCount, rule.latestReceivedAt)}
                        onViewContact={onViewContact
                          ? () => onViewContact({ address: rule.address, senderName: rule.senderName ?? null, name: label })
                          : undefined}
                        actionLabel={t('settings:contactsRestoreGroup')}
                        actionAriaLabel={t('settings:contactsRestoreGroupLabel', { name: label })}
                        busy={groupMutation.isPending
                          && groupMutation.variables?.address === rule.address
                          && (groupMutation.variables?.senderName ?? null) === (rule.senderName ?? null)}
                        onAction={() => groupMutation.mutate({
                          address: rule.address,
                          senderName: rule.senderName ?? null,
                          aggregated: false,
                          exempt: false,
                        })}
                      />
                    )
                  })}
                </ul>
              )}
            </SettingsGroup>
          )}
          {addScopePrompt && (
            <ContactAggregationDialog
              key={`add:${addScopePrompt.address}`}
              open
              address={addScopePrompt.address}
              senderName={null}
              preview={addScopePrompt.preview}
              onClose={() => setAddScopePrompt(null)}
              onConfirm={async (choice) => {
                await client.setContactAggregation(addScopePrompt.address, true, {
                  ...(choice.customName ? { customName: choice.customName } : {}),
                  groupBySubject: choice.groupBySubject,
                })
                void queryClient.invalidateQueries({ queryKey: contactKeys.aggregations() })
                void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
                setDraft('')
              }}
            />
          )}
          {renameRule && (
            <RenameAggregationDialog
              key={ruleKey(renameRule.address, renameRule.senderName)}
              open
              address={renameRule.address}
              senderName={renameRule.senderName ?? null}
              initialCustomName={renameRule.customName ?? null}
              defaultName={defaultRuleName(renameRule)}
              onClose={() => setRenameRule(null)}
              onSubmit={async (customName) => {
                await client.renameContactAggregation(renameRule.address, customName, renameRule.senderName ?? null)
                void queryClient.invalidateQueries({ queryKey: contactKeys.aggregations() })
                void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
                toast.success(t(customName ? 'mail:contactRenamed' : 'mail:contactRenameReset'))
              }}
            />
          )}
        </TabsContent>

        <TabsContent value="muted" data-settings-anchor="contacts.muted">
          <SettingsGroup
            title={groupMeta.muted.title}
            description={mutedSenders.length > 0 ? groupMeta.muted.description : undefined}
          >
            {settings.isPending ? (
              <Delayed><div className="flex justify-center p-6"><Spinner className="size-5" /></div></Delayed>
            ) : settings.isError ? (
              <SettingsLoadError
                message={t('settings:contactsMutedLoadFailed')}
                error={settings.error}
                onRetry={() => void settings.refetch()}
                disabled={settings.isFetching}
              />
            ) : mutedSenders.length === 0 ? (
              <ContactsEmpty {...groupMeta.muted} />
            ) : (
              <ul className="-mx-2 flex flex-col">
                {mutedSenders.map((address) => {
                  const meta = metaByAddress.get(normalizeSenderAddress(address))
                  const name = meta?.name ?? null
                  return (
                    <ContactRuleRow
                      key={address}
                      address={address}
                      name={name}
                      subtitle={meta && meta.messageCount > 0 ? countSubtitle(meta.messageCount, meta.latestReceivedAt) : undefined}
                      onViewContact={onViewContact ? () => onViewContact({ address, name }) : undefined}
                      actionLabel={t('settings:contactsUnmute')}
                      actionAriaLabel={t('settings:contactsUnmuteLabel', { name: name ?? address })}
                      busy={updateNotifications.isPending}
                      onAction={() => unmute(address)}
                    />
                  )
                })}
              </ul>
            )}
            <SettingsSaveError update={updateNotifications} fields={['mutedSenders']} />
          </SettingsGroup>
        </TabsContent>

        <TabsContent value="blocked" data-settings-anchor="contacts.blocked">
          <SettingsGroup
            title={groupMeta.blocked.title}
            description={blockedList.length > 0 ? groupMeta.blocked.description : undefined}
          >
            {senderRules.isLoading ? (
              <Delayed><div className="flex justify-center p-6"><Spinner className="size-5" /></div></Delayed>
            ) : senderRules.isError ? (
              <SettingsLoadError
                message={t('settings:contactsLoadFailed')}
                error={senderRules.error}
                onRetry={() => void senderRules.refetch()}
                disabled={senderRules.isPending}
              />
            ) : blockedList.length === 0 ? (
              <ContactsEmpty {...groupMeta.blocked} />
            ) : (
              <ul className="-mx-2 flex flex-col">
                {blockedList.map((rule) => {
                  const name = contactDirectory.nameFor(rule.address) ?? (rule.name?.trim() || null)
                  return (
                    <ContactRuleRow
                      key={rule.address}
                      address={rule.address}
                      name={name}
                      subtitle={countSubtitle(rule.messageCount, rule.latestReceivedAt)}
                      onViewContact={onViewContact ? () => onViewContact({ address: rule.address, name }) : undefined}
                      actionLabel={t('settings:contactsUnblock')}
                      actionAriaLabel={t('settings:contactsUnblockLabel', { name: name ?? rule.address })}
                      busy={senderRules.isPending}
                      onAction={() => void senderRules.unblockSender(rule.address, { silentToast: true })}
                    />
                  )
                })}
              </ul>
            )}
          </SettingsGroup>
        </TabsContent>
      </Tabs>
    </SettingsPage>
  )
}

function countSubtitle(count: number, latestReceivedAt: string | null) {
  return count > 0 && latestReceivedAt
    ? t('settings:contactsMessageSummary', { count, date: formatListTime(latestReceivedAt) })
    : t('settings:contactsMessageCount', { count })
}

function ContactsEmpty({ emptyIcon, emptyTitle, emptyDescription }: {
  emptyIcon: IconSvgElement
  emptyTitle: string
  emptyDescription: string
}) {
  return (
    <Empty className="py-10">
      <EmptyHeader>
        <EmptyMedia variant="icon"><HugeiconsIcon icon={emptyIcon} /></EmptyMedia>
        <EmptyTitle>{emptyTitle}</EmptyTitle>
        <EmptyDescription>{emptyDescription}</EmptyDescription>
      </EmptyHeader>
    </Empty>
  )
}

function ContactRuleRow({
  address,
  name,
  secondaryLine,
  subtitle,
  onViewContact,
  secondaryActionLabel,
  secondaryActionAriaLabel,
  onSecondaryAction,
  extraAction,
  actionLabel,
  actionAriaLabel,
  busy,
  onAction,
}: {
  address: string
  name: string | null
  secondaryLine?: string | null
  subtitle?: string
  onViewContact?: () => void
  secondaryActionLabel?: string
  secondaryActionAriaLabel?: string
  onSecondaryAction?: () => void
  extraAction?: ReactNode
  actionLabel: string
  actionAriaLabel: string
  busy: boolean
  onAction: () => void
}) {
  const label = name ?? address
  const secondLine = secondaryLine !== undefined ? secondaryLine : (name ? address : null)
  return (
    <li className="flex flex-wrap items-center gap-3 rounded-lg px-2 py-2">
      <Avatar>
        <AvatarFallback className="text-white" style={{ backgroundColor: `hsl(${avatarHue(address)} 45% 42%)` }}>
          {initials({ name, address })}
        </AvatarFallback>
      </Avatar>
      <div className="flex min-w-0 flex-1 flex-col">
        <span className="truncate text-sm font-medium select-text" title={label}>{label}</span>
        {secondLine && <span className="truncate text-xs text-muted-foreground select-text" title={secondLine}>{secondLine}</span>}
        {subtitle && <span className="truncate text-xs text-muted-foreground">{subtitle}</span>}
      </div>
      <div className="flex flex-wrap items-center gap-1.5">
        {extraAction}
        {onViewContact && (
          <Button type="button" variant="ghost" size="sm" onClick={onViewContact}>
            {t('mail:viewContactMail')}
          </Button>
        )}
        {onSecondaryAction && secondaryActionLabel && (
          <Button type="button" variant="ghost" size="sm" disabled={busy} aria-label={secondaryActionAriaLabel ?? secondaryActionLabel} onClick={onSecondaryAction}>
            {secondaryActionLabel}
          </Button>
        )}
        <Button type="button" variant="outline" size="sm" disabled={busy} aria-label={actionAriaLabel} onClick={onAction}>
          {actionLabel}
        </Button>
      </div>
    </li>
  )
}
