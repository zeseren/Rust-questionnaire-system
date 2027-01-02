<!-- [入口在哪] 条件编辑器与高级表达式里的题目、选项、矩阵子行、量表列和变量引用都由此下拉搜索选择。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 可输入关键字过滤或直接改选其他项；引用失效时保留禁用提示项，须重新选择。 -->
<!-- [主提交通道在哪] 选择后即时写回所属表达式，保存与发布由编辑器顶部固定栏统一承担。 -->
<!-- 搜索选择器保留失效引用的可见提示，并共享编辑器的只读状态。 -->
<script setup lang="ts">
import { computed, inject, ref } from 'vue'
import { Select as TSelect } from 'tdesign-vue-next'
import { editorDisabledKey } from '../editor-context'
const props = withDefaults(
  defineProps<{
    modelValue: string
    options: { value: string; label: string; disabled?: boolean }[]
    label: string
    placeholder?: string
    disabled?: boolean
  }>(),
  { placeholder: '搜索并选择' },
)
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()
const locked = inject(editorDisabledKey, ref(false))
const missing = computed(
  () =>
    props.modelValue !== '' && !props.options.some((option) => option.value === props.modelValue),
)
const selectOptions = computed(() => {
  if (!missing.value) return props.options
  return [
    { value: props.modelValue, label: '当前引用不可用，请重新选择', disabled: true },
    ...props.options,
  ]
})
const popupProps = { overlayInnerStyle: { maxWidth: 'calc(100vw - 32px)' } }
const emptyText = computed(() => (selectOptions.value.length ? '没有匹配的选项' : '暂无可选项'))
function updateValue(value: unknown) {
  emit('update:modelValue', typeof value === 'string' ? value : '')
}
</script>
<template>
  <TSelect
    class="editor-select"
    :model-value="modelValue"
    :options="selectOptions"
    :aria-label="label"
    :placeholder="placeholder"
    :disabled="disabled || locked"
    filterable
    :empty="emptyText"
    :popup-props="popupProps"
    @update:model-value="updateValue"
  />
</template>
