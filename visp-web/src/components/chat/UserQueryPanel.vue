<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useChat } from '../../composables/useChat'
import { useChatStore, type Message } from '../../stores/chat'

// 双模式：
// - 有 msg：时间线留痕模式（user_query 消息渲染，含未答/已答态）
// - 无 msg：固定面板模式（输入栏上方，读 store.pendingQuery，始终未答态）
const props = defineProps<{ msg?: Message }>()

const { respondToQuery } = useChat()
const store = useChatStore()

const customText = ref('')
const submitting = ref(false)

// 空 options = 工具审批模式（与 CLI 一致）：后端发 options: []，
// 期望 selected_index 0/1/2。
const TOOL_APPROVAL_OPTIONS = ['Allow once', 'Deny', 'Always allow']

// 当前数据源：msg 或 pendingQuery 映射成同一形状
const active = computed(() => {
  if (props.msg) {
    return {
      content: props.msg.content,
      queryId: props.msg.queryId ?? '',
      options: props.msg.options ?? [],
      allowOther: props.msg.allowOther ?? false,
      answered: props.msg.answered ?? false,
      selectedIndex: props.msg.selectedIndex,
      customText: props.msg.customText,
    }
  }
  const pq = store.pendingQuery
  if (!pq) return null
  return {
    content: pq.message,
    queryId: pq.queryId,
    options: pq.options,
    allowOther: pq.allowOther,
    answered: false,
    selectedIndex: undefined,
    customText: undefined,
  }
})

const displayOptions = computed<string[]>(() =>
  active.value && active.value.options.length > 0 ? active.value.options : TOOL_APPROVAL_OPTIONS,
)

// 是否显示自由输入（Other）：
// - 普通问题（options 非空）→ 总是显示，与提示词"Other 总是可用"一致
// - 工具审批（options 空）→ 不显示，只允许 Allow/Deny/Always allow
const showOther = computed<boolean>(
  () => !!active.value && active.value.options.length > 0,
)

// 切换问题时重置本地编辑状态
watch(
  () => active.value?.queryId,
  () => {
    customText.value = ''
    submitting.value = false
  },
)

function chooseOption(index: number): void {
  if (!active.value || submitting.value) return
  submitting.value = true
  respondToQuery(active.value.queryId, index)
}

function submitCustom(): void {
  if (!active.value || submitting.value) return
  submitting.value = true
  // selected_index = -1 表示自定义文本回答
  respondToQuery(active.value.queryId, -1, customText.value)
}
</script>

<template>
  <div v-if="active" class="flex justify-start px-4 py-2">
    <div class="max-w-[85%] rounded-2xl rounded-bl-sm bg-gray-800 px-4 py-3 shadow">
      <!-- 问题文本 -->
      <div class="mb-2 whitespace-pre-wrap text-sm text-gray-300">{{ active.content }}</div>

      <!-- 未答态：可点击选项 + 可选自定义输入 -->
      <template v-if="!active.answered">
        <div class="flex flex-col gap-2">
          <button
            v-for="(option, index) in displayOptions"
            :key="index"
            type="button"
            :disabled="submitting"
            class="query-option-btn rounded-lg border border-gray-600 bg-gray-700 px-3 py-2 text-left text-sm text-gray-100 transition-colors hover:border-blue-500 hover:bg-gray-600 disabled:cursor-not-allowed disabled:opacity-60"
            @click="chooseOption(index)"
          >
            {{ option }}
          </button>
        </div>

        <div v-if="showOther" class="mt-3">
          <textarea
            v-model="customText"
            rows="2"
            placeholder="Type a custom response…"
            class="w-full resize-none rounded-lg border border-gray-600 bg-gray-700 px-3 py-2 text-sm leading-relaxed text-gray-100 placeholder-gray-500 focus:outline-none focus:ring-1 focus:ring-blue-500"
          />
          <div class="mt-2 flex justify-end">
            <button
              type="button"
              :disabled="submitting"
              class="rounded-lg bg-blue-600 px-4 py-1.5 text-sm font-medium text-white transition-colors hover:bg-blue-500 disabled:cursor-not-allowed disabled:opacity-60"
              @click="submitCustom"
            >
              Submit
            </button>
          </div>
        </div>
      </template>

      <!-- 已答态：展示选择结果 -->
      <template v-else>
        <div class="flex flex-col gap-1.5">
          <div
            v-for="(option, index) in displayOptions"
            :key="index"
            class="query-option flex items-center justify-between rounded-lg border px-3 py-2 text-sm"
            :class="
              index === active.selectedIndex
                ? 'border-blue-500 bg-blue-600 text-white'
                : 'border-gray-700 bg-gray-800 text-gray-400'
            "
          >
            <span>{{ option }}</span>
            <span v-if="index === active.selectedIndex" class="text-xs font-medium">已选择</span>
          </div>
        </div>
        <div v-if="active.selectedIndex === -1 && active.customText" class="mt-2 text-sm text-gray-300">
          你回复: {{ active.customText }}
        </div>
      </template>
    </div>
  </div>
</template>
