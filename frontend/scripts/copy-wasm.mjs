// 把 wasm-pack 的 bundler 产物同步到 src/wasm/pkg/，让不装 Rust 工具链的前端开发者
// 也能拿到与后端同源的引擎。只复制引擎五件套：胶水脚本、导入表、模块本体与两份类型
// 声明；wasm-pack 顺带生成的 package.json / .gitignore 不进源码树。
import { cp, mkdir, readFile, rm, writeFile } from 'node:fs/promises'
import { dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { format, resolveConfig } from 'prettier'

const here = dirname(fileURLToPath(import.meta.url))
const source = resolve(here, '../../logic-wasm/pkg')
const target = resolve(here, '../src/wasm/pkg')
const files = [
  'logic_wasm.js',
  'logic_wasm_bg.js',
  'logic_wasm_bg.wasm',
  'logic_wasm.d.ts',
  'logic_wasm_bg.wasm.d.ts',
]

await mkdir(target, { recursive: true })
const config = await resolveConfig(target)
for (const file of files) {
  const destination = resolve(target, file)
  await rm(destination, { force: true })
  const input = resolve(source, file)
  if (file.endsWith('.wasm')) {
    await cp(input, destination)
    continue
  }
  let sourceText = await readFile(input, 'utf8')
  if (file === 'logic_wasm_bg.js') {
    // 未填充的指针和长度传入 WASM i32 时本就转成零。显式初始化，让异常清理路径也有确定类型。
    sourceText = sourceText
      .replace(/let (deferred\d+_[01]);/g, 'let $1 = 0;')
      .replaceAll('let ptr0, len0, ptr1, len1;', 'let ptr0 = 0, len0 = 0, ptr1 = 0, len1 = 0;')
      .replace(
        'FlowSession.prototype[Symbol.dispose] = FlowSession.prototype.free;',
        'Object.assign(FlowSession.prototype, { [Symbol.dispose]: FlowSession.prototype.free });',
      )
      .replace("'encodeInto' in cachedTextEncoder", "Reflect.has(cachedTextEncoder, 'encodeInto')")
      .replace('this.__wbg_ptr = r0;', '/** @type {number} */ this.__wbg_ptr = r0;')
      .replace(
        /export function \w+\(arg0, arg1\)/g,
        '/** @param {number} arg0 @param {number} arg1 */\n$&',
      )
      .replace(
        'new FinalizationRegistry(ptr =>',
        'new FinalizationRegistry(/** @param {number} ptr */ ptr =>',
      )
      .replace(
        'function getStringFromWasm0(ptr, len)',
        '/** @param {number} ptr @param {number} len */\n$&',
      )
      .replace(
        'function passStringToWasm0(arg, malloc, realloc)',
        '/** @param {string} arg @param {typeof wasm.__wbindgen_export} malloc @param {typeof wasm.__wbindgen_export2} [realloc] */\n$&',
      )
      .replace(
        'let cachedUint8ArrayMemory0 = null;',
        '/** @type {Uint8Array<ArrayBuffer> | null} */ $&',
      )
      .replace(
        'function takeFromExternrefTable0(idx)',
        '/** @param {number} idx @returns {unknown} */\n$&',
      )
      .replace('const value = wasm.__wbindgen_externrefs.get(idx);', '/** @type {unknown} */ $&')
      .replace('function decodeText(bytes)', '/** @param {Uint8Array<ArrayBuffer>} bytes */\n$&')
      .replace(
        'cachedTextEncoder.encodeInto = function (arg, view)',
        'cachedTextEncoder.encodeInto = /** @param {string} arg @param {Uint8Array} view */ function (arg, view)',
      )
      .replace(
        'let cachedDataViewMemory0 = null;',
        '/** @type {DataView<ArrayBuffer> | null} */ $&',
      )
      .replace('function getDataViewMemory0()', '/** @returns {DataView<ArrayBuffer>} */\n$&')
      .replace('let wasm;', `/** @type {typeof import('./logic_wasm_bg.wasm')} */\n$&`)
      .replace('export function __wbg_set_wasm(val)', '/** @param {typeof wasm} val */\n$&')
  }
  await writeFile(destination, await format(sourceText, { ...config, filepath: destination }))
}
console.log(`已同步 ${files.length} 个 wasm 产物到 ${target}`)
