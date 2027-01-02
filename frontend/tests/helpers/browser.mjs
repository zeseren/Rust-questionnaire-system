//! 前端单元测试的浏览器环境桩：只实现被测模块真正读取的 API，安装与卸载严格成对，
//! 避免多个测试文件共享全局状态。默认通过 `t.after` 自动清理，也可显式调用 `restore()`。
//!
//! 覆盖范围：
//! - `window` / `document`（标题、`documentElement.dataset`、`theme-color` meta、`<a>` 元素）与 `session-expired`
//!   事件派发所需的 `EventTarget`；
//! - `localStorage`（内存 Map，可注入读写抛错以验证容错分支）；
//! - `matchMedia`（可手动切换系统深色偏好并触发 `change` 监听器）；
//! - `location` / `history`（供 `vue-router` 的 `createWebHistory` 初始化）；
//! - `fetch` 与 `URL.createObjectURL` / `URL.revokeObjectURL`（供 `api.ts` 的传输层）；
//! - `window.setTimeout` / `window.clearTimeout`：默认委托给 `globalThis`，`timers: 'manual'`
//!   时改为手动调度，便于在 30 秒截止与下载清理定时器上同步断言。

const GLOBAL_KEYS = [
  'window',
  'document',
  'localStorage',
  'matchMedia',
  'location',
  'history',
  'fetch',
]

/** @typedef {{ method: string; headers: Record<string, string>; body: string | undefined; credentials: RequestCredentials; cache: RequestCache; signal: AbortSignal }} FetchInit */
/** @typedef {(path: string, init: FetchInit) => Promise<unknown>} FetchStub */
/** @typedef {{ read: boolean; write: boolean }} StorageFailure */
/** @typedef {{ length: number; key: (index: number) => string | null; getItem: (key: string) => string | null; setItem: (key: string, value: string) => void; removeItem: (key: string) => void; clear: () => void }} StorageStub */
/** @typedef {{ id: number; callback: (...args: unknown[]) => void; delay: number; args: unknown[] }} PendingTimer */
/** @typedef {number | ReturnType<typeof globalThis.setTimeout>} TimerId */
/** @typedef {{ pending: PendingTimer[]; cleared: TimerId[]; setTimeout: (callback: (...args: unknown[]) => void, delay?: number, ...args: unknown[]) => TimerId; clearTimeout: (id: TimerId) => void; run: () => void }} TimersStub */
/** @typedef {{ matches: boolean; media: string }} MediaChangeEvent */
/** @typedef {{ media: string; matches: boolean; addEventListener: (type: string, listener: (event: MediaChangeEvent) => void) => void; removeEventListener: (type: string, listener: (event: MediaChangeEvent) => void) => void; dispatch: () => void }} MediaQueryListStub */
/** @typedef {{ match: (query: string) => MediaQueryListStub; setSystemDark: (value: boolean) => void }} MatchMediaStub */
/** @typedef {{ protocol: string; host: string; origin: string; pathname: string; search: string; hash: string; href: string }} LocationStub */
/** @typedef {{ state: unknown; length: number; goCalls: number[]; pushState: (state: unknown, title: string, url: string) => void; replaceState: (state: unknown, title: string, url: string) => void; go: (delta: number) => void; back: () => void; forward: () => void }} HistoryStub */
/** @typedef {{ attributes: Map<string, string>; getAttribute: (name: string) => string | null; setAttribute: (name: string, value: string) => void }} MetaStub */
/** @typedef {{ tagName: string; attributes: Map<string, string>; href: string; download: string; clicks: number; click: () => void; setAttribute: (name: string, value: string) => void; remove: () => void }} ElementStub */
/** @typedef {{ addEventListener: (type: string, listener: (event: Event) => void) => void; removeEventListener: (type: string, listener: (event: Event) => void) => void; dispatchEvent: (event: Event) => boolean }} EventTargetStub */
/** @typedef {{ getPropertyValue: (property: string) => string }} ComputedStyleStub */
/** @typedef {EventTargetStub & { title: string; visibilityState: DocumentVisibilityState; documentElement: { dataset: Record<string, string>; style: Record<string, string>; setAttribute: (name: string, value: string) => void; getAttribute: (name: string) => string | null }; querySelector: (selector: string) => MetaStub | null; createElement: (tagName: string) => ElementStub }} DocumentStub */
/** @typedef {EventTargetStub & { document: DocumentStub; location: LocationStub; history: HistoryStub; localStorage: StorageStub; matchMedia: (query: string) => MediaQueryListStub; setTimeout: TimersStub['setTimeout']; clearTimeout: TimersStub['clearTimeout']; getComputedStyle: (element: unknown) => ComputedStyleStub; scrollTo: (options?: unknown) => void; fetch?: FetchStub; window?: WindowStub; self?: WindowStub }} WindowStub */
/** @typedef {{ created: string[]; revoked: string[]; blobs: Blob[] }} ObjectUrlsStub */
/** @typedef {{ window: WindowStub; document: DocumentStub; location: LocationStub; history: HistoryStub; localStorage: StorageStub; meta: MetaStub; anchors: ElementStub[]; timers: TimersStub; objectUrls: ObjectUrlsStub; failStorage: StorageFailure; fetch: FetchStub; setSystemDark: (value: boolean) => void; restore: () => void }} BrowserEnv */

/**
 * 通用事件目标桩：只保存函数监听器，派发时按注册顺序同步调用。
 * @returns {EventTargetStub}
 */
function createEventTarget() {
  /** @type {Map<string, Set<(event: Event) => void>>} */
  const listeners = new Map()
  return {
    addEventListener(type, listener) {
      if (typeof listener !== 'function') return
      if (!listeners.has(type)) listeners.set(type, new Set())
      listeners.get(type)?.add(listener)
    },
    removeEventListener(type, listener) {
      listeners.get(type)?.delete(listener)
    },
    dispatchEvent(event) {
      for (const listener of [...(listeners.get(event.type) ?? [])]) listener(event)
      return true
    },
  }
}

/**
 * 内存本地存储；`failure.read` / `failure.write` 打开时对应操作抛错。
 * @param {StorageFailure} failure
 * @returns {StorageStub}
 */
function createStorage(failure) {
  /** @type {Map<string, string>} */
  const entries = new Map()
  return {
    get length() {
      return entries.size
    },
    key(index) {
      return [...entries.keys()][index] ?? null
    },
    getItem(key) {
      if (failure.read) throw new Error('本地存储不可读取')
      return entries.get(key) ?? null
    },
    setItem(key, value) {
      if (failure.write) throw new Error('本地存储不可写入')
      entries.set(key, String(value))
    },
    removeItem(key) {
      if (failure.write) throw new Error('本地存储不可写入')
      entries.delete(key)
    },
    clear() {
      entries.clear()
    },
  }
}

/**
 * 定时器桩：manual 模式返回自增 id 并记录待执行回调。
 * @param {'manual'} [mode]
 * @returns {TimersStub}
 */
function createTimers(mode) {
  const manual = mode === 'manual'
  /** @type {PendingTimer[]} */
  const pending = []
  /** @type {TimerId[]} */
  const cleared = []
  let nextId = 1
  return {
    pending,
    cleared,
    setTimeout(callback, delay = 0, ...args) {
      if (!manual) return globalThis.setTimeout(callback, delay, ...args)
      const entry = { id: nextId++, callback, delay, args }
      pending.push(entry)
      return entry.id
    },
    clearTimeout(id) {
      if (!manual) {
        globalThis.clearTimeout(id)
        return
      }
      const index = pending.findIndex((entry) => entry.id === id)
      if (index < 0) return
      pending.splice(index, 1)
      cleared.push(id)
    },
    /** 同步执行当前全部待执行回调；回调中再次排定的定时器留在队列中。 */
    run() {
      for (const entry of pending.splice(0)) entry.callback(...entry.args)
    },
  }
}

/**
 * 深色偏好查询的匹配器；其余媒体查询一律不匹配。
 * @type {(query: string) => boolean}
 */
const isDarkQuery = (query) => String(query).includes('prefers-color-scheme: dark')

/**
 * matchMedia 桩：保留全部 MediaQueryList，便于统一切换系统偏好。
 * @param {boolean} [initialDark]
 * @returns {MatchMediaStub}
 */
function createMatchMedia(initialDark) {
  let systemDark = Boolean(initialDark)
  /** @type {Set<MediaQueryListStub>} */
  const lists = new Set()
  /** @type {(query: string) => MediaQueryListStub} */
  const match = (query) => {
    /** @type {Set<(event: MediaChangeEvent) => void>} */
    const listeners = new Set()
    /** @type {MediaQueryListStub} */
    const list = {
      media: String(query),
      matches: isDarkQuery(query) ? systemDark : false,
      addEventListener(type, listener) {
        if (type === 'change' && typeof listener === 'function') listeners.add(listener)
      },
      removeEventListener(type, listener) {
        if (type === 'change') listeners.delete(listener)
      },
      dispatch() {
        for (const listener of [...listeners])
          listener({ matches: list.matches, media: list.media })
      },
    }
    lists.add(list)
    return list
  }
  /**
   * 切换系统深色偏好，并向所有深色查询监听器派发 `change`。
   * @type {(value: boolean) => void}
   */
  const setSystemDark = (value) => {
    systemDark = Boolean(value)
    for (const list of lists) {
      if (!isDarkQuery(list.media)) continue
      list.matches = systemDark
      list.dispatch()
    }
  }
  return { match, setSystemDark }
}

/**
 * 安装浏览器环境桩。
 *
 * @param {{ after?: (restore: () => void) => void }} [t] `node:test` 的测试或钩子上下文；提供时通过 `t.after(restore)` 自动卸载。
 * @param {{ timers?: 'manual'; storageThrows?: boolean | 'read' | 'write' | 'all'; systemDark?: boolean; pathname?: string }} [options]
 * @returns {BrowserEnv}
 */
export function installBrowserEnv(t, options = {}) {
  /** 未安装桩时立即失败，避免测试误用真实网络。 */
  const unconfiguredFetch = async () => {
    throw new TypeError('测试未安装 fetch 桩')
  }

  const storageThrows = options.storageThrows
  const failure = {
    read: storageThrows === true || storageThrows === 'read' || storageThrows === 'all',
    write: storageThrows === true || storageThrows === 'write' || storageThrows === 'all',
  }
  const storage = createStorage(failure)
  const timers = createTimers(options.timers)
  const { match, setSystemDark } = createMatchMedia(options.systemDark)

  /** @type {LocationStub} */
  const location = {
    protocol: 'http:',
    host: 'localhost:5173',
    origin: 'http://localhost:5173',
    pathname: options.pathname ?? '/',
    search: '',
    hash: '',
    href: 'http://localhost:5173/',
  }
  location.href = `${location.origin}${location.pathname}`

  /**
   * 按 vue-router 传入的地址更新桩地址；不执行真实导航。
   * @type {(url: string | URL) => void}
   */
  const navigate = (url) => {
    const target = new URL(String(url), location.origin)
    location.pathname = target.pathname
    location.search = target.search
    location.hash = target.hash
    location.href = target.href
  }

  /** @type {HistoryStub} */
  const history = {
    state: null,
    length: 1,
    goCalls: [],
    pushState(state, _title, url) {
      this.state = state
      this.length += 1
      navigate(url)
    },
    replaceState(state, _title, url) {
      this.state = state
      navigate(url)
    },
    go(delta) {
      this.goCalls.push(delta)
    },
    back() {
      this.go(-1)
    },
    forward() {
      this.go(1)
    },
  }

  /** @type {MetaStub} */
  const meta = {
    attributes: new Map(),
    getAttribute(name) {
      return this.attributes.get(name) ?? null
    },
    setAttribute(name, value) {
      this.attributes.set(name, String(value))
    },
  }

  /** @type {ElementStub[]} */
  const anchors = []
  const documentElementAttributes = new Map()
  /** @type {DocumentStub} */
  const document = {
    ...createEventTarget(),
    title: '',
    visibilityState: 'visible',
    documentElement: {
      dataset: {},
      style: {},
      setAttribute(name, value) {
        documentElementAttributes.set(String(name), String(value))
      },
      getAttribute(name) {
        return documentElementAttributes.get(String(name)) ?? null
      },
    },
    querySelector(selector) {
      return selector === 'meta[name="theme-color"]' ? meta : null
    },
    createElement(tagName) {
      /** @type {ElementStub} */
      const element = {
        tagName: String(tagName).toUpperCase(),
        attributes: new Map(),
        href: '',
        download: '',
        clicks: 0,
        click() {
          this.clicks += 1
        },
        setAttribute(name, value) {
          this.attributes.set(name, String(value))
        },
        remove() {},
      }
      if (element.tagName === 'A') anchors.push(element)
      return element
    },
  }

  /** @type {ObjectUrlsStub} */
  const objectUrls = { created: [], revoked: [], blobs: [] }
  let objectUrlSequence = 0
  const urlDescriptors = {
    createObjectURL: Object.getOwnPropertyDescriptor(URL, 'createObjectURL'),
    revokeObjectURL: Object.getOwnPropertyDescriptor(URL, 'revokeObjectURL'),
  }
  /** @type {(blob: Blob) => string} */
  const createObjectUrl = (blob) => {
    const url = `blob:test/${++objectUrlSequence}`
    objectUrls.created.push(url)
    objectUrls.blobs.push(blob)
    return url
  }
  /** @type {(url: string) => void} */
  const revokeObjectUrl = (url) => {
    objectUrls.revoked.push(url)
  }
  Object.defineProperty(URL, 'createObjectURL', {
    configurable: true,
    writable: true,
    value: createObjectUrl,
  })
  Object.defineProperty(URL, 'revokeObjectURL', {
    configurable: true,
    writable: true,
    value: revokeObjectUrl,
  })

  /** @type {WindowStub} */
  const window = {
    ...createEventTarget(),
    document,
    location,
    history,
    localStorage: storage,
    matchMedia: match,
    setTimeout: timers.setTimeout,
    clearTimeout: timers.clearTimeout,
    getComputedStyle: () => ({ getPropertyValue: () => '' }),
    scrollTo() {},
  }
  window.window = window
  window.self = window

  /** @type {BrowserEnv} */
  const env = {
    window,
    document,
    location,
    history,
    localStorage: storage,
    meta,
    anchors,
    timers,
    objectUrls,
    /** 本地存储抛错开关，可随时翻转以覆盖读取与写入两条容错分支。 */
    failStorage: failure,
    fetch: unconfiguredFetch,
    setSystemDark,
    restore,
  }
  // 延迟读取 env.fetch，测试可随时替换桩实现而不必重新安装环境。
  /** @type {FetchStub} */
  const fetchProxy = (path, init) => env.fetch(path, init)
  window.fetch = fetchProxy

  /** @type {Map<string, PropertyDescriptor | undefined>} */
  const saved = new Map()
  for (const key of GLOBAL_KEYS) saved.set(key, Object.getOwnPropertyDescriptor(globalThis, key))
  /** @type {Record<string, unknown>} */
  const globals = {
    window,
    document,
    localStorage: storage,
    matchMedia: match,
    location,
    history,
    fetch: fetchProxy,
  }
  for (const [key, value] of Object.entries(globals))
    Object.defineProperty(globalThis, key, {
      configurable: true,
      writable: true,
      enumerable: true,
      value,
    })

  let restored = false
  function restore() {
    if (restored) return
    restored = true
    for (const [key, descriptor] of saved) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor)
      else Reflect.deleteProperty(globalThis, key)
    }
    if (urlDescriptors.createObjectURL) {
      Object.defineProperty(URL, 'createObjectURL', urlDescriptors.createObjectURL)
    } else {
      Reflect.deleteProperty(URL, 'createObjectURL')
    }
    if (urlDescriptors.revokeObjectURL) {
      Object.defineProperty(URL, 'revokeObjectURL', urlDescriptors.revokeObjectURL)
    } else {
      Reflect.deleteProperty(URL, 'revokeObjectURL')
    }
  }

  if (t && typeof t.after === 'function') t.after(restore)
  return env
}
