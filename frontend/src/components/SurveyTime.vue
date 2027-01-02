<!-- [入口在哪] 编辑器「定时开放/截止时间」与报表筛选的「开始/结束时间」都用此控件填写北京时间。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 清空输入即取消该时间限制；窄屏原生输入不会在日期尚未输完时丢弃正在输入的内容。 -->
<!-- [主提交通道在哪] 修改即时写回外部模型；报表由筛选表单「应用筛选」提交，编辑器由顶部固定栏保存与发布。 -->
<!-- 编辑器与报表筛选共用的北京时间日期时间输入：外部值为空串或 YYYY-MM-DDTHH:mm。 -->
<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from 'vue'
import { DatePicker as TDatePicker } from 'tdesign-vue-next'

const props = withDefaults(
  defineProps<{ modelValue: string; label: string; disabled?: boolean }>(),
  { disabled: false },
)
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()

const narrowQuery = window.matchMedia('(max-width: 640px)')
const narrow = ref(narrowQuery.matches)
function onNarrowChange(event: MediaQueryListEvent) {
  narrow.value = event.matches
}
narrowQuery.addEventListener('change', onNarrowChange)
onBeforeUnmount(() => narrowQuery.removeEventListener('change', onNarrowChange))

const pickerValue = computed(() => (props.modelValue ? props.modelValue.replace('T', ' ') : ''))

function onChange(value: unknown) {
  emit('update:modelValue', typeof value === 'string' && value ? value.replace(' ', 'T') : '')
}

function onNativeInput(event: Event) {
  const input = event.currentTarget
  if (!(input instanceof HTMLInputElement)) return
  // datetime-local 在日期时间未输完时 value 为空且 badInput 为真，此时不写回空串以免清掉半截输入。
  if (input.value === '' && input.validity.badInput) return
  emit('update:modelValue', input.value)
}
</script>
<template>
  <label class="field">
    {{ label }}
    <input
      v-if="narrow"
      type="datetime-local"
      :value="modelValue"
      :disabled="disabled"
      @input="onNativeInput"
    />
    <TDatePicker
      v-else
      :model-value="pickerValue"
      value-type="YYYY-MM-DD HH:mm"
      format="YYYY-MM-DD HH:mm"
      enable-time-picker
      allow-input
      :need-confirm="false"
      clearable
      :disabled="disabled"
      @change="onChange"
    />
  </label>
</template>
