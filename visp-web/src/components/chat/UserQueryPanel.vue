<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useChat } from '../../composables/useChat'
import type { Message } from '../../stores/chat'

const props = defineProps<{ msg: Message }>()

const { respondToQuery } = useChat()

const customText = ref('')
const submitting = ref(false)

// 空 options = 工具审批模式（与 CLI 一致）：后端发 options: []，
// 期望 selected_index 0/1/2。
const TOOL_APPROVAL_OPTIONS = ['Allow once', 'Deny', 'Always allow']

const displayOptions = computed<string[]>(() =>
  props.msg.options && props.msg.options.length > 0 ? props.msg.options : TOOL_APPROVAL_OPTIONS,
)

// 切换问题时重置本地编辑状态
watch(
  () => props.msg.queryId,
  () => {
    customText.value = ''
    submitting.value = false
  },
)

function chooseOption(index: number): void {
  if (submitting.value) return
  submitting.value = true
  respondToQuery(props.msg.queryId!, index)
}

function submitCustom(): void {
  if (submitting.value) return
  submitting.value = true
  // selected_index = -1 表示自定义文本回答
  respondToQuery(props.msg.queryId!, -1, customText.value)
}
</script>

<template>
  <div class="flex justify-start px-4 py-2">
    <div class="max-w-[85%] rounded-2xl rounded-bl-sm bg-gray-800 px-4 py-3 shadow">
      <!-- 问题文本 -->
      <div class="mb-2 whitespace-pre-wrap text-sm text-gray-300">{{ msg.content }}</div>

      <!-- 未答态：可点击选项 + 可选自定义输入 -->
      <template v-if="!msg.answered">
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

        <div v-if="msg.allowOther" class="mt-3">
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
              index === msg.selectedIndex
                ? 'border-blue-500 bg-blue-600 text-white'
                : 'border-gray-700 bg-gray-800 text-gray-400'
            "
          >
            <span>{{ option }}</span>
            <span v-if="index === msg.selectedIndex" class="text-xs font-medium">已选择</span>
          </div>
        </div>
        <div v-if="msg.selectedIndex === -1 && msg.customText" class="mt-2 text-sm text-gray-300">
          你回复: {{ msg.customText }}
        </div>
      </template>
    </div>
  </div>
</template>
