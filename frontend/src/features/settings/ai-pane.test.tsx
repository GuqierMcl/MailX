import { describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor, within } from '@/test/render'
import { testClient } from '@/features/accounts/test-fixtures'
import type { AiCatalog, AiConnectionState, AiModel, AiState, SaveAiConnection } from '@/generated/accounts'
import { MailxClientError } from '@/lib/mailx-client'
import { AiPane } from './ai-pane'
import { QuickAiSetupDialog } from './ai-provider-dialog'
import { AiProviderIcon } from './ai-provider-icon'
import { SettingsDialog } from './settings-dialog'

const MODELS: AiModel[] = [
  { id: 'big', name: 'Big Model', contextLength: 200000, outputLength: 8000, toolCall: true, source: 'provider' },
  { id: 'small', name: 'Small Model', contextLength: null, outputLength: null, toolCall: null, source: 'provider' },
]
const PRESET: AiModel = { id: 'preset-only', name: 'Preset Model', contextLength: 64000, outputLength: null, toolCall: null, source: 'catalog' }
const CATALOG: AiCatalog = {
  providers: [
    { id: 'openai', name: 'OpenAI', protocol: 'openaiCompatible', baseUrl: 'https://api.openai.com/v1', builtIn: true },
    { id: 'ollama', name: 'Ollama', protocol: 'openaiCompatible', baseUrl: 'http://localhost:11434/v1', builtIn: true, local: true },
    { id: 'zeta', name: 'Zeta', protocol: 'openaiCompatible', baseUrl: 'https://zeta.example/v1', builtIn: false },
    { id: 'alpha', name: 'Alpha', protocol: 'anthropic', baseUrl: 'https://alpha.example/v1', builtIn: false },
  ],
  updatedAt: null, stale: false, refreshError: null,
}
const failure = (code: 'aiKeyRejected' | 'aiModelNotFound' | 'aiNetwork') => new MailxClientError({ code, message: 'x', field: null })
const connection = (over: Partial<AiConnectionState> = {}): AiConnectionState => ({
  id: 'c1', providerId: 'openai', name: 'OpenAI', protocol: 'openaiCompatible', baseUrl: 'https://api.openai.com/v1', useProxy: false, hasKey: true, ...over,
})

/** A client whose AI settings behave like the real ones: saved changes come back in the next state. */
function setup(initial: Partial<AiState> = {}, catalog: AiCatalog = CATALOG) {
  const client = testClient()
  let state: AiState = { connections: [], defaultModel: null, translationModel: null, route: { kind: 'direct' }, proxyPasswordSet: false, ...initial }
  client.aiState.mockImplementation(async () => state)
  client.aiCatalog.mockResolvedValue(catalog)
  client.aiListModels.mockImplementation(async (_id, source) => source === 'catalog' ? [PRESET] : MODELS)
  client.aiSaveConnection.mockImplementation(async (request: SaveAiConnection) => {
    const id = request.id ?? 'new-1'
    const old = state.connections.find((entry) => entry.id === id)
    const saved: AiConnectionState = {
      id,
      providerId: request.providerId,
      name: request.name,
      protocol: request.protocol,
      baseUrl: request.baseUrl,
      useProxy: request.useProxy,
      hasKey: request.apiKey === null ? old?.hasKey ?? false : request.apiKey !== '',
      headerNames: request.headers !== undefined ? request.headers.map((h) => h.name) : old?.headerNames,
      models: old?.models,
      ...(request.verify ? { cachedModelCount: MODELS.length } : {}),
    }
    state = { ...state, connections: old ? state.connections.map((entry) => entry.id === id ? saved : entry) : [...state.connections, saved] }
    return { state, connectionId: id, models: request.verify ? MODELS : null }
  })
  client.aiSaveModel.mockImplementation(async (request) => {
    state = {
      ...state,
      connections: state.connections.map((entry) => {
        if (entry.id !== request.connectionId) return entry
        const list = entry.models ?? []
        const models = list.some((m) => m.id === request.model.id)
          ? list.map((m) => m.id === request.model.id ? request.model : m)
          : [...list, request.model]
        return { ...entry, models }
      }),
    }
    return state
  })
  client.aiRemoveModel.mockImplementation(async (connectionId, modelId) => {
    state = {
      ...state,
      connections: state.connections.map((entry) =>
        entry.id === connectionId ? { ...entry, models: (entry.models ?? []).filter((m) => m.id !== modelId) } : entry,
      ),
    }
    return state
  })
  client.aiRemoveConnection.mockImplementation(async (id: string) => {
    state = { ...state, connections: state.connections.filter((entry) => entry.id !== id), defaultModel: state.defaultModel?.connectionId === id ? null : state.defaultModel, translationModel: state.translationModel?.connectionId === id ? null : state.translationModel }
    return state
  })
  client.aiSetDefaultModel.mockImplementation(async (model) => { state = { ...state, defaultModel: model }; return state })
  render(<AiPane client={client} />)
  return client
}

describe('AI settings: providers', () => {
  it('offers only the selected gateway model levels and saves translation separately from chat', async () => {
    const c = connection()
    const scope = JSON.stringify([c.id,c.baseUrl,c.protocol,c.providerId,'upstream','group/model'])
    const client = setup({ connections:[c], defaultModel: {
      connectionId:c.id, modelId:'group/model', name:'Model', contextLength:null, outputLength:null,
      reasoning: { scope, owner:'upstream', capabilities:{ toggle:false, efforts:['none','high','max'],minBudget:null,maxBudget:null } },
    } })
    const translation = await screen.findByRole('combobox', { name:'翻译' })
    const assistant = screen.getByRole('combobox', { name:'助手与聊天' })
    expect(translation).toHaveTextContent('关闭')
    expect(assistant).toHaveTextContent('跟随默认')
    await userEvent.click(translation)
    expect(screen.queryByRole('option', { name:'低' })).toBeNull()
    await userEvent.click(await screen.findByRole('option', { name:'最高' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenCalledWith({ translation: expect.objectContaining({ reasoning: { [scope]: 'max' } }) }))
    expect(assistant).toHaveTextContent('跟随默认')
  })

  it('saves the edited token budget when Apply is clicked', async () => {
    const c = connection({ protocol: 'anthropic', providerId: 'alpha', baseUrl: 'https://alpha.example/v1' })
    const scope = JSON.stringify([c.id, c.baseUrl, c.protocol, c.providerId, null, 'model'])
    const client = setup({ connections: [c], defaultModel: {
      connectionId: c.id, modelId: 'model', name: 'Model', contextLength: null, outputLength: 8192,
      reasoning: { scope, owner: null, capabilities: { toggle: false, efforts: [], minBudget: 1024, maxBudget: 6144 } },
    } })
    await userEvent.click(await screen.findByRole('combobox', { name: '翻译' }))
    await userEvent.click(await screen.findByRole('option', { name: '思考 token 预算' }))
    const input = await screen.findByRole('spinbutton', { name: '思考 token 预算' })
    await userEvent.clear(input)
    await userEvent.type(input, '4096')
    await userEvent.click(screen.getByRole('button', { name: '应用' }))
    expect(client.updateSettings).toHaveBeenLastCalledWith({ translation: expect.objectContaining({ reasoning: { [scope]: { budget: 4096 } } }) })
  })

  it('starts empty with one line and an add button', async () => {
    setup()
    expect(await screen.findByText('还没有连接服务商。')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '添加服务商' })).toBeInTheDocument()
    expect(screen.getByRole('combobox', { name: '默认模型' })).toBeDisabled()
    expect(screen.getByText('先添加服务商。')).toBeInTheDocument()
  })

  it('adds a built-in provider, connects, and saves the chosen model as the default', async () => {
    const client = setup()
    await userEvent.click(await screen.findByRole('button', { name: '添加服务商' }))
    const dialog = await screen.findByRole('dialog')
    // Built-ins first, then Custom, then the rest by name.
    const rows = within(dialog).getAllByRole('option').map((row) => row.textContent)
    expect(rows).toEqual(['O', 'Ollama本机', '自定义', 'Alpha', 'Zeta'].map((name, index) => index === 0 ? expect.stringContaining('OpenAI') : name === 'Ollama本机' ? expect.stringContaining('Ollama') : expect.stringContaining(name)))
    expect(within(dialog).getByText('本机')).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('option', { name: /OpenAI/ }))
    expect(within(dialog).getByText('api.openai.com')).toBeInTheDocument()
    expect(within(dialog).queryByLabelText('名称')).not.toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '修改名称与接口地址' }))
    expect(await within(dialog).findByLabelText('名称')).toHaveValue('OpenAI')
    expect(within(dialog).getByLabelText('接口地址')).toHaveValue('https://api.openai.com/v1')
    expect(within(dialog).getByLabelText('协议')).toHaveTextContent('OpenAI 兼容')
    expect(within(dialog).queryByLabelText('使用代理')).not.toBeInTheDocument()
    await userEvent.type(within(dialog).getByLabelText('API 密钥'), ' sk-test ')
    await userEvent.click(within(dialog).getByRole('button', { name: '连接' }))
    expect(client.aiSaveConnection).toHaveBeenCalledWith({
      id: null, providerId: 'openai', name: 'OpenAI', protocol: 'openaiCompatible', baseUrl: 'https://api.openai.com/v1', useProxy: false, apiKey: 'sk-test', verify: true,
    })
    expect(await screen.findByRole('heading', { name: '选择模型' })).toBeInTheDocument()
    await userEvent.click(await screen.findByRole('option', { name: /Big Model/ }))
    expect(client.aiListModels).not.toHaveBeenCalled()
    await waitFor(() => expect(client.aiSetDefaultModel).toHaveBeenCalledWith({ connectionId: 'new-1', modelId: 'big', name: 'Big Model', contextLength: 200000, outputLength: 8000, toolCall: true }))
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    expect(screen.getByRole('combobox', { name: '默认模型' })).toHaveTextContent('Big Model')
    expect(screen.getByText(/api\.openai\.com/)).toBeInTheDocument()
  })

  it('refreshes a stale catalog in the background and ignores a failed refresh', async () => {
    const client = setup({}, { ...CATALOG, stale: true })
    client.aiCatalog.mockImplementation(async (refresh) => {
      if (refresh) throw failure('aiNetwork')
      return { ...CATALOG, stale: true }
    })
    await userEvent.click(await screen.findByRole('button', { name: '添加服务商' }))
    expect(await screen.findByRole('option', { name: /Zeta/ })).toBeInTheDocument()
    await waitFor(() => expect(client.aiCatalog).toHaveBeenCalledWith(true))
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })

  it('shows protocol, endpoint preview, +/v1 helper and advanced headers for a custom provider', async () => {
    const client = setup({ route: { kind: 'proxy', proxyKind: 'socks5', host: 'p', port: 1080, username: '' } })
    await userEvent.click(await screen.findByRole('button', { name: '添加服务商' }))
    await userEvent.click(await screen.findByRole('option', { name: /自定义/ }))
    const dialog = await screen.findByRole('dialog')
    expect(within(dialog).getByLabelText('名称')).toHaveValue('')
    expect(within(dialog).getByLabelText('协议')).toHaveTextContent('OpenAI 兼容')
    expect(within(dialog).getByRole('button', { name: '连接' })).toBeDisabled()
    await userEvent.type(within(dialog).getByLabelText('名称'), 'Mine')
    await userEvent.type(within(dialog).getByLabelText('接口地址'), 'http://localhost:8080')
    expect(within(dialog).getByText(/http:\/\/localhost:8080\/chat\/completions/)).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '+ 补全 /v1' }))
    expect(within(dialog).getByLabelText('接口地址')).toHaveValue('http://localhost:8080/v1')
    await userEvent.click(within(dialog).getByRole('button', { name: /高级设置/ }))
    expect(within(dialog).getByRole('switch', { name: '使用代理' })).toBeChecked()
    await userEvent.click(within(dialog).getByRole('button', { name: '添加请求头' }))
    await userEvent.type(within(dialog).getByLabelText('请求头名称'), 'X-Gateway')
    await userEvent.type(within(dialog).getByLabelText('请求头值'), 'secret-1')
    await userEvent.click(within(dialog).getByRole('button', { name: '连接' }))
    expect(client.aiSaveConnection).toHaveBeenCalledWith(expect.objectContaining({
      providerId: 'custom',
      name: 'Mine',
      baseUrl: 'http://localhost:8080/v1',
      useProxy: true,
      apiKey: null,
      headers: [{ name: 'X-Gateway', value: 'secret-1' }],
      verify: true,
    }))
  })

  it('shows the error when connecting fails, and can save anyway', async () => {
    const client = setup()
    const save = client.aiSaveConnection.getMockImplementation()!
    client.aiSaveConnection.mockImplementationOnce(async () => { throw failure('aiKeyRejected') })
    await userEvent.click(await screen.findByRole('button', { name: '添加服务商' }))
    await userEvent.click(await screen.findByRole('option', { name: /OpenAI/ }))
    await userEvent.type(await screen.findByLabelText('API 密钥'), 'bad')
    await userEvent.click(screen.getByRole('button', { name: '连接' }))
    expect(await screen.findByText('密钥无效或没有权限')).toBeInTheDocument()
    expect(client.aiSetDefaultModel).not.toHaveBeenCalled()
    client.aiSaveConnection.mockImplementation(save)
    await userEvent.click(screen.getByRole('button', { name: '仍然保存' }))
    expect(client.aiSaveConnection).toHaveBeenLastCalledWith(expect.objectContaining({ apiKey: 'bad', verify: false }))
    // The models were not fetched while saving, so the next step loads local models.
    expect(await screen.findByRole('heading', { name: '选择模型' })).toBeInTheDocument()
    expect(await screen.findByRole('option', { name: /Small Model/ })).toBeInTheDocument()
    expect(client.aiListModels).toHaveBeenCalledWith('new-1', 'local')
  })

  it('can choose a preset after connecting without a model listing', async () => {
    const client = setup()
    const save = client.aiSaveConnection.getMockImplementation()!
    client.aiSaveConnection.mockImplementationOnce(async (input) => ({ ...(await save(input)), models: null }))
    await userEvent.click(await screen.findByRole('button', { name: '添加服务商' }))
    await userEvent.click(await screen.findByRole('option', { name: /OpenAI/ }))
    await userEvent.click(screen.getByRole('button', { name: '连接' }))
    expect(await screen.findByText('此连接不提供模型列表。')).toBeInTheDocument()
    expect(client.aiListModels).not.toHaveBeenCalled()
    await userEvent.click(screen.getByRole('tab', { name: '预设目录' }))
    await userEvent.click(await screen.findByRole('option', { name: /Preset Model/ }))
    expect(client.aiListModels).toHaveBeenCalledExactlyOnceWith('new-1', 'catalog')
    expect(client.aiSetDefaultModel).toHaveBeenCalledWith(expect.objectContaining({ connectionId: 'new-1', modelId: 'preset-only' }))
  })

  it('closes after saving when a default model already exists', async () => {
    const model = { connectionId: 'c1', modelId: 'big', name: 'Big Model', contextLength: null, outputLength: null }
    const client = setup({ connections: [connection()], defaultModel: model })
    await userEvent.click(await screen.findByRole('button', { name: '添加服务商' }))
    await userEvent.click(await screen.findByRole('option', { name: /Alpha/ }))
    await userEvent.click(await screen.findByRole('button', { name: '连接' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    expect(client.aiSetDefaultModel).not.toHaveBeenCalled()
  })

  it('edits without touching the key unless asked, and clears it on request', async () => {
    const client = setup({ connections: [connection()] })
    await userEvent.click(await screen.findByRole('button', { name: '编辑 OpenAI' }))
    const dialog = await screen.findByRole('dialog')
    expect(within(dialog).getByLabelText('API 密钥')).toHaveAttribute('placeholder', '已保存')
    await userEvent.clear(within(dialog).getByLabelText('名称'))
    await userEvent.type(within(dialog).getByLabelText('名称'), 'Work')
    await userEvent.click(within(dialog).getByRole('button', { name: '保存' }))
    expect(client.aiSaveConnection).toHaveBeenLastCalledWith(expect.objectContaining({ id: 'c1', name: 'Work', apiKey: null }))
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    expect(screen.getByText('Work')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '编辑 Work' }))
    await userEvent.click(await screen.findByRole('button', { name: '清除' }))
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(client.aiSaveConnection).toHaveBeenLastCalledWith(expect.objectContaining({ id: 'c1', apiKey: '' }))
    expect(await screen.findByText('未设置密钥')).toBeInTheDocument()
  })

  it('manages custom models, context window, thinking override and inline test in the Models tab', async () => {
    const client = setup({ connections: [connection()] })
    client.aiTest.mockResolvedValueOnce({ latencyMs: 650 })
    await userEvent.click(await screen.findByRole('button', { name: '管理 OpenAI 的模型' }))
    const dialog = await screen.findByRole('dialog')
    await userEvent.click(await within(dialog).findByRole('button', { name: '添加模型' }))
    await userEvent.type(within(dialog).getByLabelText('模型 ID'), 'ep-ark-001')
    await userEvent.type(within(dialog).getByLabelText('显示名称（选填）'), 'DeepSeek 方舟')
    await userEvent.click(within(dialog).getByRole('combobox', { name: '上下文窗口' }))
    await userEvent.click(await screen.findByRole('option', { name: '128K (131,072)' }))
    await userEvent.click(within(dialog).getByRole('combobox', { name: '思考能力' }))
    await userEvent.click(await screen.findByRole('option', { name: '开关模式（开启 / 关闭）' }))
    await userEvent.click(within(dialog).getByRole('button', { name: '测试' }))
    expect(client.aiTest).toHaveBeenCalledWith('c1', 'ep-ark-001')
    expect(await within(dialog).findByText('可用 · 0.7 秒')).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '保存模型' }))
    await waitFor(() => expect(client.aiSaveModel).toHaveBeenCalledWith({
      connectionId: 'c1',
      model: {
        id: 'ep-ark-001',
        name: 'DeepSeek 方舟',
        contextLength: 131072,
        thinking: { mode: 'toggle' },
      },
    }))
  })

  it('marks a provider without a key, except one that runs on this computer', async () => {
    setup({ connections: [
      connection({ id: 'a', name: 'No key', hasKey: false }),
      connection({ id: 'b', providerId: 'ollama', name: 'Home', hasKey: false, baseUrl: 'http://localhost:11434/v1' }),
    ] })
    expect(await screen.findByText('localhost:11434')).toBeInTheDocument()
    await waitFor(() => expect(screen.getAllByText('未设置密钥')).toHaveLength(1))
  })

  it('removes a provider after one confirmation and clears the default model that used it', async () => {
    const model = { connectionId: 'c1', modelId: 'big', name: 'Big Model', contextLength: null, outputLength: null }
    const client = setup({ connections: [connection()], defaultModel: model })
    await userEvent.click(await screen.findByRole('button', { name: '移除 OpenAI' }))
    expect(client.aiRemoveConnection).not.toHaveBeenCalled()
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '移除' }))
    expect(client.aiRemoveConnection).toHaveBeenCalledWith('c1')
    expect(await screen.findByText('还没有连接服务商。')).toBeInTheDocument()
    expect(screen.getByRole('combobox', { name: '默认模型' })).toBeDisabled()
  })
})

describe('AI settings: default model', () => {
  const two = [connection(), connection({ id: 'c2', name: 'Second', providerId: 'anthropic' })]

  it('lists each connection live when opened, keeps going when one fails, and saves a snapshot', async () => {
    const client = setup({ connections: two })
    client.aiListModels.mockImplementation(async (id) => { if (id === 'c2') throw failure('aiNetwork'); return MODELS })
    await userEvent.click(await screen.findByRole('combobox', { name: '默认模型' }))
    expect(client.aiListModels).toHaveBeenCalledTimes(2)
    expect(await screen.findByText('连不上服务商')).toBeInTheDocument()
    expect(screen.getByText('200K 上下文')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('option', { name: /Small Model/ }))
    await waitFor(() => expect(client.aiSetDefaultModel).toHaveBeenCalledWith({ connectionId: 'c1', modelId: 'small', name: 'Small Model', contextLength: null, outputLength: null }))
    expect(await screen.findByRole('combobox', { name: '默认模型' })).toHaveTextContent('Small Model')
  })

  it('searches, and accepts a typed model id for the chosen provider', async () => {
    const client = setup({ connections: two })
    await userEvent.click(await screen.findByRole('combobox', { name: '默认模型' }))
    await userEvent.type(await screen.findByPlaceholderText('搜索或输入模型 ID'), 'big')
    await waitFor(() => expect(screen.queryAllByRole('option', { name: /Small Model/ })).toHaveLength(0))
    expect(screen.getAllByRole('option', { name: /Big Model/ })).toHaveLength(2)
    await userEvent.clear(screen.getByPlaceholderText('搜索或输入模型 ID'))
    await userEvent.type(screen.getByPlaceholderText('搜索或输入模型 ID'), 'my-model')
    const manual = await screen.findAllByRole('option', { name: '使用“my-model”' })
    expect(manual).toHaveLength(2)
    await userEvent.click(manual[1])
    await waitFor(() => expect(client.aiSetDefaultModel).toHaveBeenCalledWith({ connectionId: 'c2', modelId: 'my-model', name: 'my-model', contextLength: null, outputLength: null }))
  })

  it('opens immediately from local cache without blocking on live API and supports explicit refresh', async () => {
    const client = setup({ connections: [connection()] })
    client.aiListModels.mockImplementation(async (_id, source) => {
      if (source === 'provider') return new Promise(() => undefined)
      if (source === 'catalog') return [PRESET]
      return MODELS
    })
    await userEvent.click(await screen.findByRole('combobox', { name: '默认模型' }))
    expect(await screen.findByRole('tab', { name: '已存与接口' })).toHaveAttribute('aria-selected', 'true')
    expect(await screen.findByRole('option', { name: /Big Model/ })).toBeInTheDocument()
    expect(client.aiListModels).toHaveBeenCalledExactlyOnceWith('c1', 'local')

    // Even when live refresh hangs, cached models and Presets tab stay fully usable (#421).
    await userEvent.click(screen.getByRole('button', { name: '获取模型' }))
    expect(client.aiListModels).toHaveBeenCalledWith('c1', 'provider')
    expect(screen.getByRole('option', { name: /Big Model/ })).toBeInTheDocument()

    await userEvent.click(screen.getByRole('tab', { name: '预设目录' }))
    const preset = await screen.findByRole('option', { name: /Preset Model/ })
    expect(screen.getByText('预设模型未经当前连接验证。')).toBeInTheDocument()
    await userEvent.click(preset)
    expect(client.aiSetDefaultModel).toHaveBeenCalledExactlyOnceWith({ connectionId: 'c1', modelId: 'preset-only', name: 'Preset Model', contextLength: 64000, outputLength: null })
    expect(client.aiSaveConnection).not.toHaveBeenCalled()
  })

  it('shows same-name gateway models separately and tests the exact selected IDs', async () => {
    const client = setup({ connections: [connection({ providerId: 'custom', name: 'Magpie', baseUrl: 'http://localhost:3425/v1' })] })
    client.aiListModels.mockResolvedValue([
      { ...MODELS[1], name: 'GPT Demo', id: 'openai/gpt-demo', ownedBy: 'Work account' },
      { ...MODELS[1], name: 'GPT Demo', id: 'relay/openai/gpt-demo', ownedBy: 'Personal account' },
    ])
    const picker = await screen.findByRole('combobox', { name: '默认模型' })
    await userEvent.click(picker)
    expect(await screen.findAllByRole('option', { name: /GPT Demo/ })).toHaveLength(2)
    expect(screen.getByText('Magpie · Work account')).toBeInTheDocument()
    expect(screen.getByText('Magpie · Personal account')).toBeInTheDocument()

    for (const [owner, id] of [['Personal account', 'relay/openai/gpt-demo'], ['Work account', 'openai/gpt-demo']]) {
      const search = await screen.findByPlaceholderText('搜索或输入模型 ID')
      await userEvent.type(search, owner)
      const options = await screen.findAllByRole('option', { name: /GPT Demo/ })
      expect(options).toHaveLength(1)
      expect(options[0]).toHaveTextContent(id)
      await userEvent.click(options[0])
      await waitFor(() => expect(picker).toHaveTextContent('GPT Demo'))
      expect(client.aiSetDefaultModel).toHaveBeenLastCalledWith(expect.objectContaining({ connectionId: 'c1', modelId: id }))
      await userEvent.click(screen.getByRole('button', { name: '测试' }))
      expect(client.aiTest).toHaveBeenLastCalledWith('c1', id)
      if (owner === 'Personal account') await userEvent.click(picker)
    }
  })

  it('loads presets from a refreshed catalog without waiting for the live endpoint', async () => {
    const client = setup({ connections: [connection()] }, { ...CATALOG, stale: true })
    let refreshCatalog: (catalog: AiCatalog) => void = () => undefined
    const refresh = new Promise<AiCatalog>((resolve) => { refreshCatalog = resolve })
    client.aiCatalog.mockImplementation(async (force) => force ? refresh : { ...CATALOG, stale: true })
    client.aiListModels.mockImplementation(async (_id, source) => source === 'provider' ? new Promise(() => undefined) : [])
    await userEvent.click(await screen.findByRole('combobox', { name: '默认模型' }))
    await userEvent.click(await screen.findByRole('tab', { name: '预设目录' }))
    await waitFor(() => expect(client.aiListModels).toHaveBeenCalledWith('c1', 'catalog'))
    expect(screen.getByRole('status')).toHaveTextContent('加载中')
    client.aiListModels.mockResolvedValueOnce([PRESET])
    refreshCatalog({ ...CATALOG, updatedAt: '2026-11-19T00:00:00Z' })
    expect(await screen.findByRole('option', { name: /Preset Model/ })).toBeInTheDocument()
    expect(client.aiCatalog.mock.calls.filter(([force]) => force)).toHaveLength(1)
  })

  it('tests the default model and shows how long it took', async () => {
    const model = { connectionId: 'c1', modelId: 'big', name: 'Big Model', contextLength: null, outputLength: null }
    const client = setup({ connections: [connection()], defaultModel: model })
    expect(await screen.findByRole('button', { name: '测试' })).toBeEnabled()
    client.aiTest.mockResolvedValueOnce({ latencyMs: 1234 })
    await userEvent.click(screen.getByRole('button', { name: '测试' }))
    expect(client.aiTest).toHaveBeenCalledWith('c1', 'big')
    expect(await screen.findByText('可用 · 1.2 秒')).toBeInTheDocument()
    client.aiTest.mockRejectedValueOnce(failure('aiModelNotFound'))
    await userEvent.click(screen.getByRole('button', { name: '测试' }))
    expect(await screen.findByText('找不到这个模型，请检查模型 ID 或接口地址路径（如 /v1）')).toBeInTheDocument()
    expect(screen.queryByText('可用 · 1.2 秒')).not.toBeInTheDocument()
  })

  it('shows the network route summary under Advanced and links to Network settings', async () => {
    const onNavigate = vi.fn()
    const client = testClient()
    client.aiState.mockResolvedValue({
      connections: [connection()],
      defaultModel: null,
      translationModel: null,
      route: { kind: 'inherit' },
      proxyPasswordSet: false,
    })
    render(<AiPane client={client} onNavigate={onNavigate} />)
    const toggle = await screen.findByRole('button', { name: /^高级/ })
    expect(toggle).toHaveAttribute('aria-expanded', 'false')
    expect(toggle).toHaveTextContent('跟随应用默认（默认）')
    await userEvent.click(toggle)
    await userEvent.click(await screen.findByRole('button', { name: '在网络设置中修改…' }))
    expect(onNavigate).toHaveBeenCalledExactlyOnceWith('network')
  })

  it('edits context window and sampling parameters directly beside the selected model', async () => {
    const c = connection()
    const client = setup({
      connections: [c],
      defaultModel: {
        connectionId: c.id,
        modelId: 'my-unlisted-model',
        name: 'my-unlisted-model',
        contextLength: null,
        outputLength: null,
      },
    })
    await userEvent.click(await screen.findByRole('button', { name: '修改 my-unlisted-model 的模型参数' }))
    const dialog = await screen.findByRole('dialog')
    expect(within(dialog).getByText('编辑模型参数')).toBeInTheDocument()

    const contextTrigger = within(dialog).getByRole('combobox', { name: '上下文窗口' })
    expect(contextTrigger).toHaveTextContent('自动（默认 64K）')
    await userEvent.click(contextTrigger)
    await userEvent.click(await screen.findByRole('option', { name: '自定义…' }))
    const customContext = within(dialog).getByLabelText('自定义上下文窗口（Token）')
    await userEvent.type(customContext, '100000')

    const tempInput = within(dialog).getByLabelText('温度（Temperature）')
    const topPInput = within(dialog).getByLabelText('核采样（Top P）')
    await userEvent.type(tempInput, '0.6')
    await userEvent.type(topPInput, '0.9')

    await userEvent.click(within(dialog).getByRole('button', { name: '保存模型' }))
    await waitFor(() => expect(client.aiSaveModel).toHaveBeenCalledWith({
      connectionId: c.id,
      model: {
        id: 'my-unlisted-model',
        contextLength: 100000,
        temperature: 0.6,
        topP: 0.9,
      },
    }))

    // Reopening the parameter dialog for an overridden model shows "恢复默认" and clears overrides via aiRemoveModel.
    await userEvent.click(await screen.findByRole('button', { name: '修改 my-unlisted-model 的模型参数' }))
    const dialog2 = await screen.findByRole('dialog')
    const resetBtn = await within(dialog2).findByRole('button', { name: '恢复默认' })
    expect(within(dialog2).queryByRole('button', { name: '删除模型' })).toBeNull()
    await userEvent.click(resetBtn)
    await waitFor(() => expect(client.aiRemoveModel).toHaveBeenCalledWith(c.id, 'my-unlisted-model'))
  })
})

describe('provider icon', () => {
  const svg = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M0 0h24v24z"/></svg>'

  it('draws a downloaded logo as a mask and never puts the SVG in the page', async () => {
    const client = testClient()
    client.aiProviderIcon.mockResolvedValue({ mimeType: 'image/svg+xml', data: btoa(svg) })
    const { container } = render(<AiProviderIcon client={client} providerId="groq" name="Groq" />)
    const mask = await screen.findByTestId('ai-provider-mask')
    expect(mask.style.maskImage).toContain(`data:image/svg+xml;base64,${btoa(svg)}`)
    expect(container.querySelector('svg')).toBeNull()
    expect(container.innerHTML).not.toContain('<path')
  })

  it.each(['openai', 'magpie', 'xai'])('uses the bundled logo of %s without asking the host', (providerId) => {
    const client = testClient()
    render(<AiProviderIcon client={client} providerId={providerId} name={providerId} />)
    expect(screen.getByTestId('ai-provider-mask').style.maskImage).toMatch(/^url\("(data:image\/svg\+xml|\/).*svg/)
    expect(client.aiProviderIcon).not.toHaveBeenCalled()
  })

  it('falls back to the first letter on failure, when nothing is found, and for custom', async () => {
    const client = testClient()
    client.aiProviderIcon.mockRejectedValueOnce(failure('aiNetwork'))
    const { unmount } = render(<AiProviderIcon client={client} providerId="x" name="zeta" />)
    expect(await screen.findByTestId('ai-provider-initial')).toHaveTextContent('Z')
    await waitFor(() => expect(client.aiProviderIcon).toHaveBeenCalled())
    expect(screen.getByTestId('ai-provider-initial')).toBeInTheDocument()
    unmount()
    client.aiProviderIcon.mockResolvedValueOnce(null)
    const second = render(<AiProviderIcon client={client} providerId="y" name="Yo" />)
    await waitFor(() => expect(client.aiProviderIcon).toHaveBeenCalledTimes(2))
    expect(second.container.querySelector('[data-testid="ai-provider-initial"]')).toHaveTextContent('Y')
    second.unmount()
    render(<AiProviderIcon client={client} providerId="custom" name="Mine" />)
    expect(screen.getByTestId('ai-provider-initial')).toHaveTextContent('M')
    expect(client.aiProviderIcon).toHaveBeenCalledTimes(2)
  })

  it('refuses data that is not base64 SVG', async () => {
    const client = testClient()
    client.aiProviderIcon.mockResolvedValue({ mimeType: 'image/svg+xml', data: '");}</style><script>' })
    render(<AiProviderIcon client={client} providerId="evil" name="Evil" />)
    await waitFor(() => expect(client.aiProviderIcon).toHaveBeenCalled())
    expect(screen.getByTestId('ai-provider-initial')).toBeInTheDocument()
  })
})

describe('settings navigation', () => {
  it('lists AI in the integrations group, before MCP', async () => {
    render(<SettingsDialog client={testClient()} target={{ section: 'general' }} onClose={() => undefined} />)
    const group = await screen.findByTestId('settings-nav-group-integrations')
    expect(within(group).getAllByRole('button').map((button) => button.textContent)).toEqual(['AI', 'MCP', '同步与备份'])
  })
})

describe('QuickAiSetupDialog', () => {
  it('connects a preset, saves default model, grants consent and optionally enables AI translation', async () => {
    const client = testClient()
    let state: AiState = { connections: [], defaultModel: null, translationModel: null, route: { kind: 'direct' }, proxyPasswordSet: false }
    client.aiState.mockImplementation(async () => state)
    client.aiCatalog.mockResolvedValue(CATALOG)
    client.aiSaveConnection.mockImplementation(async (request: SaveAiConnection) => {
      const saved: AiConnectionState = { id: 'q1', providerId: request.providerId, name: request.name, protocol: request.protocol, baseUrl: request.baseUrl, useProxy: request.useProxy, hasKey: Boolean(request.apiKey) }
      state = { ...state, connections: [saved] }
      return { state, connectionId: 'q1', models: MODELS }
    })
    client.aiSetDefaultModel.mockImplementation(async (model) => { state = { ...state, defaultModel: model }; return state })
    const onClose = () => undefined
    render(<QuickAiSetupDialog client={client} open onClose={onClose} />)

    const dialog = await screen.findByRole('dialog')
    await userEvent.click(await within(dialog).findByRole('option', { name: /OpenAI/ }))
    await userEvent.type(await within(dialog).findByLabelText('API 密钥'), 'sk-quick')
    await userEvent.click(within(dialog).getByRole('button', { name: '连接' }))

    const translateToggle = await within(dialog).findByRole('checkbox', { name: '同时将该模型用于邮件翻译' })
    expect(translateToggle).not.toBeChecked()
    await userEvent.click(translateToggle)
    await userEvent.click(within(dialog).getByRole('button', { name: '启用 AI' }))

    await waitFor(() => expect(client.aiSetDefaultModel).toHaveBeenCalledWith(expect.objectContaining({ connectionId: 'q1', modelId: 'big' })))
    expect(client.assistantGrantConsent).toHaveBeenCalledOnce()
    expect(client.updateSettings).toHaveBeenCalledWith(expect.objectContaining({
      translation: expect.objectContaining({ provider: 'ai', consentedProvider: 'ai' }),
    }))
  })
})
