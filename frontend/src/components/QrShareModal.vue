<!-- [入口在哪] 工作台已发布问卷卡片行「二维码」与编辑器顶栏/回收设置分享区。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 弹窗右上角关闭按钮、底部左侧「关闭」与 Esc 键随时退出，不改动任何服务端设置。 -->
<!-- [主提交通道在哪] 底部右侧唯一主按钮「下载高清海报 PNG」，次级提供「下载矢量 SVG」与「复制渠道链接」。 -->
<script setup lang="ts">
import { computed, ref } from 'vue'
import {
  Button as TButton,
  Checkbox as TCheckbox,
  CheckTag as TCheckTag,
  Input as TInput,
} from 'tdesign-vue-next'
import '../share.css'
import { downloadBlob } from '../api'
import { dateTime, sanitizeChannel, shareLink } from '../format'
import { encodeQr, qrPathData, renderQrSvg, type QrMatrix } from '../qr'
import { useNotice } from '../stores'
import Icon from './Icon.vue'
import Modal from './Modal.vue'

const props = defineProps<{
  surveyId: string
  title: string
  openAt?: string | null
  deadline?: string | null
  hasAccessCode?: boolean
  maxResponses?: number | null
  completeCount?: number
}>()

defineEmits<{ close: [] }>()

const notice = useNotice()
const channelInput = ref('')
const includeAccessCode = ref(false)
const posterAccessCode = ref('')
const exporting = ref(false)
const quickChannels = ['302教室投屏', '一食堂海报', '年级微信群']

const displayTitle = computed(() => props.title.trim() || '无标题问卷')
const cleanChannel = computed(() => sanitizeChannel(channelInput.value))
const channelInvalid = computed(() => channelInput.value.trim().length > 0 && !cleanChannel.value)
const targetLink = computed(() => shareLink(props.surveyId, cleanChannel.value))

const qrState = computed<{ matrix: QrMatrix | null; error: string }>(() => {
  try {
    return { matrix: encodeQr(targetLink.value), error: '' }
  } catch (reason) {
    return {
      matrix: null,
      error: reason instanceof Error ? reason.message : '链接过长，无法生成二维码。',
    }
  }
})

// ISO/IEC 18004 静区至少 4 个模块，预览与 SVG 导出共用
const QR_MARGIN = 4
// 画框内容区上限 182px（原 196px 画框扣除左右各 6px 内边距与 1px 边框）
const QR_PREVIEW_INNER_PX = 182
const qrViewSize = computed(() =>
  qrState.value.matrix ? qrState.value.matrix.size + QR_MARGIN * 2 : 21 + QR_MARGIN * 2,
)
const qrModulePx = computed(() => Math.max(1, Math.floor(QR_PREVIEW_INNER_PX / qrViewSize.value)))
const qrSvgPx = computed(() => qrViewSize.value * qrModulePx.value)
const qrPath = computed(() =>
  qrState.value.matrix ? qrPathData(qrState.value.matrix, QR_MARGIN) : '',
)

const accessCodeNote = computed(() => {
  if (!props.hasAccessCode) return ''
  const manual = posterAccessCode.value.trim()
  if (includeAccessCode.value && manual) return `访问口令：${manual}`
  return '需输入课堂 / 访问口令参与填写'
})

const posterMetaLines = computed(() => {
  const lines: string[] = []
  if (props.openAt) lines.push(`开放时间 · ${dateTime(props.openAt)}`)
  if (props.deadline) lines.push(`截止时间 · ${dateTime(props.deadline)}`)
  if (props.maxResponses != null) lines.push(`有效限额 · ${props.maxResponses} 份（满额自动停收）`)
  if (accessCodeNote.value) lines.push(accessCodeNote.value)
  return lines
})

function fileStem(): string {
  const safeChannel = cleanChannel.value
    ? `-${cleanChannel.value.replaceAll(/[^\p{L}\p{N}_-]+/gu, '_').slice(0, 16)}`
    : ''
  return `wenxu-${props.surveyId.slice(0, 8)}${safeChannel}`
}

function selectLinkText(_value: unknown, context: { e: FocusEvent }) {
  if (context.e.target instanceof HTMLInputElement) context.e.target.select()
}

function togglePreset(preset: string) {
  channelInput.value = cleanChannel.value === preset ? '' : preset
}

async function copyChannelLink() {
  try {
    await navigator.clipboard.writeText(targetLink.value)
    notice.show(
      cleanChannel.value ? `渠道「${cleanChannel.value}」链接已复制。` : '填写链接已复制。',
    )
  } catch {
    notice.show('复制失败，请选中链接后手动复制。')
  }
}

function downloadSvg() {
  if (!qrState.value.matrix) return
  const svg = renderQrSvg(qrState.value.matrix, {
    margin: QR_MARGIN,
    darkColor: '#181715',
    lightColor: '#fdfcfa',
    title: `${displayTitle.value} 问卷二维码`,
  })
  downloadBlob(new Blob([svg], { type: 'image/svg+xml;charset=utf-8' }), `${fileStem()}-qr.svg`)
  notice.show('矢量 SVG 二维码已开始下载。')
}

function wrapCanvasText(
  ctx: CanvasRenderingContext2D,
  text: string,
  maxWidth: number,
  maxLines: number,
): string[] {
  const chars = [...text]
  const lines: string[] = []
  let current = ''
  for (let i = 0; i < chars.length; i++) {
    const next = current + chars[i]!
    if (ctx.measureText(next).width <= maxWidth) {
      current = next
    } else {
      if (current) lines.push(current)
      current = chars[i]!
      if (lines.length === maxLines - 1) {
        let tail = current
        for (let j = i + 1; j < chars.length; j++) {
          if (ctx.measureText(`${tail}${chars[j]!}…`).width <= maxWidth) tail += chars[j]!
          else {
            tail += '…'
            break
          }
        }
        lines.push(tail)
        return lines
      }
    }
  }
  if (current) lines.push(current)
  return lines
}

async function downloadPosterPng() {
  const matrix = qrState.value.matrix
  if (!matrix || exporting.value) return
  exporting.value = true
  try {
    const scale = 3
    const width = 420
    const canvas = document.createElement('canvas')
    const ctx = canvas.getContext('2d')
    if (!ctx) throw new Error('浏览器暂不支持画布导出。')

    // 在异步 toBlob 前冻结标题、渠道与元信息，避免导出期间随输入变化
    const posterTitle = displayTitle.value
    const posterChannel = cleanChannel.value
    const metaLines = [...posterMetaLines.value]
    const downloadName = `${fileStem()}-poster.png`

    // 先按实际字体测量标题换行与渠道胶囊，再计算画布高度
    ctx.font = '700 22px "Songti SC", "STSong", "Noto Serif SC", "SimSun", Georgia, serif'
    const titleLines = wrapCanvasText(ctx, posterTitle, width - 84, 3)
    const badgeText = posterChannel ? `渠道 · ${posterChannel}` : ''
    ctx.font = '600 11px "JetBrains Mono", "Cascadia Mono", Consolas, ui-monospace, monospace'
    const badgeW = posterChannel ? Math.min(width - 96, ctx.measureText(badgeText).width + 24) : 0

    const titleLineHeight = 30
    let cursorY = 102 + titleLines.length * titleLineHeight
    const badgeY = cursorY - 6
    if (posterChannel) cursorY += 30
    const cardSize = 248
    const cardX = (width - cardSize) / 2
    const cardY = cursorY + 6
    const metaLineHeight = 21
    const metaStartY = cardY + cardSize + 30
    const metaLastBaseline =
      metaLines.length > 0 ? metaStartY + (metaLines.length - 1) * metaLineHeight : cardY + cardSize
    const dividerY = Math.max(cardY + cardSize + 42, metaLastBaseline + 24)
    const height = dividerY + 62

    canvas.width = width * scale
    canvas.height = height * scale
    ctx.scale(scale, scale)

    // 宣纸基底与极淡稿纸经纬线
    ctx.fillStyle = '#f5f2eb'
    ctx.fillRect(0, 0, width, height)
    ctx.strokeStyle = 'rgba(135, 129, 119, 0.09)'
    ctx.lineWidth = 0.75
    for (let x = 24; x < width; x += 24) {
      ctx.beginPath()
      ctx.moveTo(x, 0)
      ctx.lineTo(x, height)
      ctx.stroke()
    }
    for (let y = 24; y < height; y += 24) {
      ctx.beginPath()
      ctx.moveTo(0, y)
      ctx.lineTo(width, y)
      ctx.stroke()
    }

    // 双线书页边框
    ctx.strokeStyle = '#181715'
    ctx.lineWidth = 1.5
    ctx.strokeRect(16, 16, width - 32, height - 32)
    ctx.strokeStyle = '#cbc4b5'
    ctx.lineWidth = 1
    ctx.strokeRect(22, 22, width - 44, height - 44)

    // 顶部朱砂眉题
    ctx.textAlign = 'center'
    ctx.fillStyle = '#c84b31'
    ctx.font = '600 11px "JetBrains Mono", "Cascadia Mono", Consolas, ui-monospace, monospace'
    ctx.fillText('WENXU · 校园问卷邀约', width / 2, 54)

    ctx.strokeStyle = '#e2ddd2'
    ctx.lineWidth = 1
    ctx.beginPath()
    ctx.moveTo(52, 66)
    ctx.lineTo(width - 52, 66)
    ctx.stroke()

    // 宋体问卷标题（最多 3 行）
    ctx.fillStyle = '#181715'
    ctx.font = '700 22px "Songti SC", "STSong", "Noto Serif SC", "SimSun", Georgia, serif'
    let titleY = 102
    for (const line of titleLines) {
      ctx.fillText(line, width / 2, titleY)
      titleY += titleLineHeight
    }

    // 可选渠道标签胶囊
    if (posterChannel) {
      ctx.font = '600 11px "JetBrains Mono", "Cascadia Mono", Consolas, ui-monospace, monospace'
      const badgeX = (width - badgeW) / 2
      ctx.fillStyle = '#e7eef7'
      ctx.strokeStyle = '#b9cde6'
      ctx.lineWidth = 1
      ctx.fillRect(badgeX, badgeY, badgeW, 22)
      ctx.strokeRect(badgeX, badgeY, badgeW, 22)
      ctx.fillStyle = '#294c7a'
      ctx.fillText(badgeText, width / 2, badgeY + 15)
    }

    // 宣纸白二维码画框
    ctx.fillStyle = '#fdfcfa'
    ctx.strokeStyle = '#cbc4b5'
    ctx.lineWidth = 1
    ctx.fillRect(cardX, cardY, cardSize, cardSize)
    ctx.strokeRect(cardX, cardY, cardSize, cardSize)

    // 松烟墨码点：按最终画布像素的整数模块边长与共同边界绘制，四周保留至少 QR_MARGIN 模块静区
    const deviceCardX = Math.round(cardX * scale)
    const deviceCardY = Math.round(cardY * scale)
    const innerPadPx = 16 * scale
    const availablePx = cardSize * scale - innerPadPx * 2
    const totalModules = matrix.size + QR_MARGIN * 2
    const modulePx = Math.max(1, Math.floor(availablePx / totalModules))
    const qrPx = totalModules * modulePx
    const qrOriginX = deviceCardX + innerPadPx + Math.floor((availablePx - qrPx) / 2)
    const qrOriginY = deviceCardY + innerPadPx + Math.floor((availablePx - qrPx) / 2)
    ctx.save()
    ctx.setTransform(1, 0, 0, 1, 0, 0)
    ctx.fillStyle = '#181715'
    for (let r = 0; r < matrix.size; r++) {
      const row = matrix.modules[r]!
      for (let c = 0; c < matrix.size; c++) {
        if (!row[c]) continue
        ctx.fillRect(
          qrOriginX + (QR_MARGIN + c) * modulePx,
          qrOriginY + (QR_MARGIN + r) * modulePx,
          modulePx,
          modulePx,
        )
      }
    }
    ctx.restore()

    // 底部等宽元信息与扫码指引
    ctx.font = '500 11px "JetBrains Mono", "Cascadia Mono", Consolas, ui-monospace, monospace'
    let metaY = metaStartY
    for (const line of metaLines) {
      ctx.fillStyle = line.includes('口令') ? '#c84b31' : '#57534d'
      ctx.fillText(line, width / 2, metaY)
      metaY += metaLineHeight
    }

    ctx.strokeStyle = '#e2ddd2'
    ctx.lineWidth = 1
    ctx.beginPath()
    ctx.moveTo(72, dividerY)
    ctx.lineTo(width - 72, dividerY)
    ctx.stroke()

    ctx.fillStyle = '#181715'
    ctx.font = '600 12px "Inter", "PingFang SC", "Microsoft YaHei", sans-serif'
    ctx.fillText('微信 / 手机浏览器扫码参与', width / 2, height - 38)

    const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, 'image/png'))
    if (!blob) throw new Error('生成 PNG 图片失败，请重试。')
    downloadBlob(blob, downloadName)
    notice.show('高清海报 PNG 已开始下载。')
  } catch (reason) {
    notice.show(reason instanceof Error ? reason.message : '海报导出失败，请稍后重试。')
  } finally {
    exporting.value = false
  }
}
</script>
<template>
  <Modal title="分享二维码与海报" wide @close="$emit('close')">
    <div class="qr-share-layout">
      <section class="qr-poster-stage" aria-label="纸墨海报预览">
        <div class="qr-poster-card">
          <div class="qr-poster-inner">
            <p class="qr-poster-eyebrow">WENXU · 校园问卷邀约</p>
            <h3 class="qr-poster-title">{{ displayTitle }}</h3>
            <span v-if="cleanChannel" class="qr-poster-channel">渠道 · {{ cleanChannel }}</span>
            <div v-if="qrState.matrix" class="qr-code-frame">
              <svg
                class="qr-code-svg"
                :width="qrSvgPx"
                :height="qrSvgPx"
                :viewBox="`0 0 ${qrViewSize} ${qrViewSize}`"
                shape-rendering="crispEdges"
                role="img"
                :aria-label="`${displayTitle} 填写二维码`"
              >
                <rect :width="qrViewSize" :height="qrViewSize" fill="#fdfcfa" />
                <path fill="#181715" :d="qrPath" />
              </svg>
            </div>
            <p v-else class="qr-error-box">{{ qrState.error }}</p>
            <div v-if="posterMetaLines.length" class="qr-poster-meta">
              <p
                v-for="line in posterMetaLines"
                :key="line"
                :class="{ 'is-accent': line.includes('口令') }"
              >
                {{ line }}
              </p>
            </div>
            <p class="qr-poster-foot">微信 / 手机浏览器扫码参与</p>
          </div>
        </div>
      </section>

      <section class="qr-share-controls form-stack">
        <label class="field">
          分发渠道标签（可选）
          <TInput
            v-model="channelInput"
            :maxlength="32"
            placeholder="例如：302教室投屏、一食堂海报、年级微信群"
          />
        </label>
        <div class="qr-preset-chips" role="group" aria-label="常用渠道预设">
          <TCheckTag
            v-for="preset in quickChannels"
            :key="preset"
            class="qr-preset-chip"
            role="button"
            :checked="cleanChannel === preset"
            :aria-pressed="cleanChannel === preset"
            @change="togglePreset(preset)"
          >
            {{ preset }}
          </TCheckTag>
        </div>
        <p v-if="channelInvalid" class="danger-text hint">
          渠道标签需为 1–32 个有效字符且不能包含换行或控制字符，当前暂不附带渠道参数。
        </p>
        <p v-else class="hint">
          输入渠道标签后会实时附带
          <code>?ch=</code>
          参数，答卷报表将按渠道分别统计回收效果。
        </p>

        <label class="field">
          当前分享链接
          <TInput :model-value="targetLink" input-class="mono" readonly @focus="selectLinkText" />
        </label>

        <div v-if="hasAccessCode" class="qr-access-option form-stack">
          <div class="qr-access-head">
            <Icon name="lock" />
            <strong>该问卷已启用访问口令保护</strong>
          </div>
          <p class="hint">
            为防公开张贴泄露口令，海报默认仅提示「需输入访问口令」。若仅用于班群内部发图，可手动附注口令。
          </p>
          <TCheckbox v-model="includeAccessCode">在海报附注口令</TCheckbox>
          <label v-if="includeAccessCode" class="field">
            海报展示口令（不会上传或修改服务端设置）
            <TInput
              v-model="posterAccessCode"
              input-class="mono"
              :maxlength="16"
              autocomplete="off"
              placeholder="输入要印在海报上的 4–16 位口令"
            />
          </label>
        </div>

        <p v-if="qrState.matrix" class="hint mono">
          ISO/IEC 18004 · Version {{ qrState.matrix.version }}（{{ qrState.matrix.size }}×{{
            qrState.matrix.size
          }}）· 纠错等级 M（15%）
        </p>
      </section>
    </div>

    <template #footer>
      <div class="actions between qr-modal-footer">
        <TButton theme="default" variant="outline" type="button" @click="$emit('close')">
          关闭
        </TButton>
        <div class="actions">
          <TButton theme="default" variant="outline" type="button" @click="copyChannelLink">
            <template #icon><Icon name="copy" /></template>
            复制渠道链接
          </TButton>
          <TButton
            theme="default"
            variant="outline"
            type="button"
            :disabled="!qrState.matrix"
            @click="downloadSvg"
          >
            <template #icon><Icon name="download" /></template>
            下载矢量 SVG
          </TButton>
          <TButton
            theme="primary"
            type="button"
            :disabled="!qrState.matrix || exporting"
            :loading="exporting"
            @click="downloadPosterPng"
          >
            <template #icon><Icon name="download" /></template>
            {{ exporting ? '正在生成海报…' : '下载高清海报 PNG' }}
          </TButton>
        </div>
      </div>
    </template>
  </Modal>
</template>
